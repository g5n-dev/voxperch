//! 管道编排（T02 范围：音频捕获 → 电平事件 → 下游采样流；
//! T02.5 起 ASR 桥接管采样流：partial/final → subtitle 事件；
//! T03 起翻译 dispatcher 接管 final：译文回填 subtitle-updated；
//! T03.5 补 watchdog 健康快照 / 翻译链路原位热切换）。

#[cfg(test)]
mod apple_test;

pub mod backpressure;
pub mod level;
pub mod watchdog;

use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::asr::system::SystemSpeechEngine;
use crate::asr::{AsrError, AsrMode, AsrSink};
use crate::audio::{AudioError, AudioSource, CaptureHandle, SourceKind, SampleReceiver, TARGET_RATE};
use crate::events::{
    AudioLevelPayload, ErrorPayload, HeartbeatPayload, SubtitleLinePayload, SubtitlePartialPayload,
};
use crate::translate::{EngineKind, TranslationRequest};

/// 心跳间隔（架构 D8：每 5s）
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
/// watchdog 判停阈值（D8：Running 态 15s 无心跳/音频停滞 → 自动重建）
pub const WATCHDOG_STALL_AFTER: Duration = Duration::from_secs(15);
/// supervisor 巡检间隔
pub const WATCHDOG_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// partial 渲染节流（架构 R10-③：≥150ms 合并一次，避免逐 token 重排）
const PARTIAL_THROTTLE: Duration = Duration::from_millis(150);

/// 事件出口（Tauri AppHandle 的事件转发闭包，避免 pipeline 直接依赖 tauri 类型）。
/// Send+Sync+'static：被电平线程与 ASR 线程（Speech 回调触达）共享
pub trait EventSink: Send + Sync + 'static {
    fn audio_level(&self, payload: AudioLevelPayload);
    fn heartbeat(&self, payload: HeartbeatPayload);
    fn subtitle_partial(&self, payload: SubtitlePartialPayload);
    fn subtitle_line(&self, payload: SubtitleLinePayload);
    fn error(&self, payload: ErrorPayload);
}

/// 翻译配置（T03）：Pipeline::start 参数。
/// P1 修复：source_lang 由 ASR locale 派生（locale 主语言子 tag），
/// 引擎层据此显式翻译方向——取代模型对「是否已译」的猜测
#[derive(Clone)]
pub struct TranslateConfig {
    pub engine: EngineKind,
    pub source_lang: String,
    pub target_lang: String,
}

/// 管道健康快照（T03.5 watchdog 数据源；Default = 从未心跳/从未收帧）
#[derive(Debug, Clone, Default)]
pub struct Health {
    pub running: bool,
    /// 最后一次心跳时刻（None = 尚未产生心跳）
    pub last_heartbeat: Option<Instant>,
    /// 最后一次收到音频帧的时刻（None = 尚无音频）
    pub last_audio: Option<Instant>,
    /// 累计音频秒数（来源 level 检测器）
    pub audio_seconds: f64,
    /// 累计 final 行数（部分链路可用性证据）
    pub final_count: u64,
    /// 累计 partial 数
    pub partial_count: u64,
}

impl Health {
    /// watchdog 判停口径：心跳停滞超阈值（启动宽限由 supervisor 结合 uptime 判定）
    pub fn heartbeat_stalled(&self, threshold: Duration) -> bool {
        match self.last_heartbeat {
            Some(t) => t.elapsed() > threshold,
            None => false,
        }
    }

    /// 音频帧停滞（None = 尚无音频，不判停——静音场景 tap 持续供帧不受影响）
    pub fn audio_stalled(&self, threshold: Duration) -> bool {
        match self.last_audio {
            Some(t) => t.elapsed() > threshold,
            None => false,
        }
    }
}

/// 管道线程写 / watchdog 读的健康槽（松耦合：线程只更新数值，判停逻辑在 supervisor）
#[derive(Default)]
pub struct HealthSlot {
    pub inner: Mutex<Health>,
}

fn asr_error_payload(e: &AsrError) -> ErrorPayload {
    ErrorPayload {
        code: e.code().to_string(),
        user_hint: e.user_hint(),
        detail: Some(e.to_string()),
    }
}

/// 翻译入队端口（T03.5）：AsrEventSink 与管道共享。
/// 可换通道——swap_translate 时旧通道 replace 为新 dispatcher 入口，
/// 音频/ASR 流不中断，切换期间 final 原文照常上屏（译文丢一句可接受）。
///
/// P1 修复（Iteration #17）：携带 source_lang（ASR locale 主语言派生），
/// 引擎层据此显式翻译方向 + 同语言确定性短路（不再让模型猜「是否已译」）
#[derive(Clone)]
pub struct TranslateFeeder {
    tx: Option<backpressure::TranslationSender>,
    source_lang: String,
    target_lang: String,
}

impl TranslateFeeder {
    pub fn new(
        tx: backpressure::TranslationSender,
        source_lang: String,
        target_lang: String,
    ) -> Self {
        Self { tx: Some(tx), source_lang, target_lang }
    }

    /// 无通道构造（ASR-only：final 只上原文不送翻译）
    pub fn disabled(source_lang: String, target_lang: String) -> Self {
        Self { tx: None, source_lang, target_lang }
    }

    /// 停止送翻译（ASR-only 切换：后续 final 只上原文）
    pub fn disable(&mut self) {
        self.tx = None;
    }

    /// 换新 dispatcher 入口（引擎/语言切换）
    pub fn swap(
        &mut self,
        tx: backpressure::TranslationSender,
        source_lang: String,
        target_lang: String,
    ) {
        self.tx = Some(tx);
        self.source_lang = source_lang;
        self.target_lang = target_lang;
    }

    /// 源语言更新（set_asr_language 热重启时无需换通道，仅更新语言）
    pub fn set_source_lang(&mut self, source_lang: String) {
        self.source_lang = source_lang;
    }

    /// 当前语言对快照（ASR 语言热更新入口用）
    pub fn langs(&self) -> (String, String) {
        (self.source_lang.clone(), self.target_lang.clone())
    }

    /// 当前目标语言（embed 延迟克隆）
    pub fn send(&self, line_id: &str, text: &str) {
        if let Some(tx) = self.tx.as_ref() {
            if !text.trim().is_empty() {
                let _ = tx.send(TranslationRequest {
                    line_id: line_id.to_string(),
                    text: text.to_string(),
                    source_lang: self.source_lang.clone(),
                    target_lang: self.target_lang.clone(),
                });
            }
        }
    }
}

/// ASR → 事件转发（管道线程持有；Speech 框架线程回调进入此 sink）
struct AsrEventSink {
    sink: std::sync::Arc<dyn EventSink>,
    /// partial 节流：上次发出时间
    last_partial: Mutex<Instant>,
    /// 上次 partial 文本（去重）
    last_partial_text: Mutex<String>,
    /// 健康快照（final/partial 计数）
    health: std::sync::Arc<HealthSlot>,
    /// 翻译入队（T03.5：与 Pipeline 共享的可换通道端口；无通道 = ASR-only）
    translate: std::sync::Arc<Mutex<TranslateFeeder>>,
}

impl AsrSink for AsrEventSink {
    fn partial(&self, text: &str) {
        // R10 三层治理之渲染节流：150ms 内合并；文本相同不重发
        let mut last = self.last_partial.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() < PARTIAL_THROTTLE {
            return;
        }
        let mut last_text = self
            .last_partial_text
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *last_text == text {
            return;
        }
        *last = Instant::now();
        *last_text = text.to_string();
        self.sink.subtitle_partial(SubtitlePartialPayload {
            text: text.to_string(),
        });
        let mut h = self.health.inner.lock().unwrap_or_else(|e| e.into_inner());
        h.partial_count += 1;
    }

    fn final_result(&self, text: &str) {
        if text.trim().is_empty() { return; }
        self.last_partial_text.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let id = ulid::Ulid::new().to_string();
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.sink.subtitle_line(SubtitleLinePayload {
            id: id.clone(),
            ts,
            source_text: text.to_string(),
            translated_text: None,
        });
        {
            let mut h = self.health.inner.lock().unwrap_or_else(|e| e.into_inner());
            h.final_count += 1;
        }
        // T03.5：final 送翻译（feeder 无通道时短路 = ASR-only）
        self.translate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(&id, text);
    }

    fn asr_error(&self, err: &AsrError) {
        log::error!("asr error: {err}");
        self.sink.error(asr_error_payload(err));
    }
}

/// 运行中的管道（音频源 + 分发线程 + ASR 消费线程 + 翻译 dispatcher）
pub struct Pipeline {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 捕获句柄（Drop 自动停设备）
    _capture: CaptureHandle,
    /// 16k mono 采样流转发端（ASR 消费线程从这里收）
    sample_tx: Option<mpsc::Sender<Vec<f32>>>,
    /// ASR 消费线程（stop 后 join 回收）
    asr_worker: Option<thread::JoinHandle<()>>,
    /// 翻译 dispatcher（T03；stop 时先停——内部线程链随通道断流退出）
    translate: Option<backpressure::TranslateDispatcher>,
    /// 翻译入队端口（与 ASR sink 共享；swap/disable 原位生效，T03.5）
    pub feeder: std::sync::Arc<Mutex<TranslateFeeder>>,
    /// 管道线程 JoinHandle（stop 后短暂等待回收）
    worker: Option<thread::JoinHandle<()>>,
    /// 健康快照槽（管道线程写 / supervisor 读）
    health: std::sync::Arc<HealthSlot>,
    started_at: Instant,
    /// watchdog 自动重启预算（防失败-重启风暴；耗尽后停管道转 error）
    restart_budget: u32,
}

pub(crate) enum Recognition {
    System(String, AsrMode),
    Whisper(String, String),
    Service(std::sync::Arc<crate::asr::service::AudioService>, String),
}

impl Pipeline {
    /// 启动管道：捕获 → resample（源内完成）→ 电平/心跳事件 + 采样分流；
    /// asr = Some((locale, mode)) 时启动 ASR 消费线程（T02.5）；
    /// translate = Some(cfg) 且 engine != Off 时启动翻译 dispatcher（T03）
    pub fn start(
        source: &mut dyn AudioSource,
        sink: Box<dyn EventSink>,
        asr: Option<(String, AsrMode)>,
        translate: Option<TranslateConfig>,
        translate_sink: std::sync::Arc<dyn backpressure::TranslateSink>,
        engine_factory: backpressure::EngineFactory,
    ) -> Result<Self, AudioError> {
        Self::start_with_budget(source, sink, asr, translate, translate_sink, engine_factory, 3)
    }

    /// start 完整形态（supervisor 自动恢复每次重启消耗一档预算）
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_budget(
        source: &mut dyn AudioSource,
        sink: Box<dyn EventSink>,
        asr: Option<(String, AsrMode)>,
        translate: Option<TranslateConfig>,
        translate_sink: std::sync::Arc<dyn backpressure::TranslateSink>,
        engine_factory: backpressure::EngineFactory,
        restart_budget: u32,
    ) -> Result<Self, AudioError> {
        let route = asr.map(|(locale,mode)| match mode {
            AsrMode::Whisper => {
                let (path,lang) = locale.rsplit_once("::").ok_or_else(|| AudioError::DeviceStart("缺少模型路径和语言".into()))?;
                Ok(Recognition::Whisper(path.into(),lang.into()))
            }
            AsrMode::Service => Err(AudioError::DeviceStart("请先确认音频服务".into())),
            _ => Ok(Recognition::System(locale, mode)),
        }).transpose()?;
        Self::start_configured(source,sink,route,translate,translate_sink,engine_factory,restart_budget)
    }

    pub(crate) fn start_configured(
        source: &mut dyn AudioSource,
        sink: Box<dyn EventSink>,
        asr: Option<Recognition>,
        translate: Option<TranslateConfig>,
        translate_sink: std::sync::Arc<dyn backpressure::TranslateSink>,
        engine_factory: backpressure::EngineFactory,
        restart_budget: u32,
    ) -> Result<Self, AudioError> {
        let kind = source.kind();
        let capture = source.start()?;
        let samples = capture.samples;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // 下游事件汇共享给两个线程（电平/心跳线程 + ASR 消费线程）
        let sink = std::sync::Arc::from(sink);
        let health = std::sync::Arc::new(HealthSlot::default());

        // 翻译 dispatcher（T03）：embedded / ollama 档启动（off 档 None——final 短路不送翻译）
        let translate_dispatcher = match &translate {
            Some(cfg) if cfg.engine != EngineKind::Off => Some(
                (engine_factory)(cfg.engine, translate_sink)
                    .map_err(|e| AudioError::DeviceStart(format!("translate dispatcher: {e}")))?,
            ),
            _ => None,
        };

        // 翻译入队端口（T03.5）：ASR sink 与 Pipeline 共享同一实例，
        // swap_translate/disable_translate 原位换通道，音频/ASR 流不中断
        let feeder = std::sync::Arc::new(Mutex::new(match (&translate, &translate_dispatcher) {
            (Some(cfg), Some(d)) => {
                TranslateFeeder::new(d.new_feeder(), cfg.source_lang.clone(), cfg.target_lang.clone())
            }
            _ => TranslateFeeder::disabled(
                translate
                    .as_ref()
                    .map(|c| c.source_lang.clone())
                    .unwrap_or_default(),
                translate.as_ref().map(|c| c.target_lang.clone()).unwrap_or_default(),
            ),
        }));

        // ASR 消费线程（T02.5）：16k mono 流 → Speech 桥 → partial/final 事件
        let (sample_tx, asr_worker) = if let Some(route) = asr {
            let (tx, rx) = mpsc::channel::<Vec<f32>>();
            let thread_stop = std::sync::Arc::clone(&stop);
            let asr_sink: std::sync::Arc<dyn AsrSink> = std::sync::Arc::new(AsrEventSink {
                sink: std::sync::Arc::clone(&sink),
                last_partial: Mutex::new(Instant::now() - PARTIAL_THROTTLE),
                last_partial_text: Mutex::new(String::new()),
                health: std::sync::Arc::clone(&health),
                translate: std::sync::Arc::clone(&feeder),
            });
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let wait_ready = matches!(&route,Recognition::System(..));
            let worker = thread::Builder::new()
                .name("ls-asr".into())
                .spawn(move || run_asr(route, rx, asr_sink, thread_stop, ready_tx))
                .map_err(|e| AudioError::DeviceStart(format!("spawn asr thread: {e}")))?;
            if wait_ready {
                // The capture button must not show a running session after Speech failed.
                ready_rx.recv().map_err(|_| AudioError::DeviceStart("语音识别线程异常退出".into()))?
                    .map_err(AudioError::DeviceStart)?;
            }
            (Some(tx), Some(worker))
        } else {
            (None, None)
        };

        // 电平/心跳线程：消费捕获流并转发给 ASR（sample_tx）
        let thread_stop = std::sync::Arc::clone(&stop);
        let thread_tx = sample_tx.clone();
        let health_for_thread = std::sync::Arc::clone(&health);
        let worker = thread::Builder::new()
            .name("ls-pipeline".into())
            .spawn(move || {
                run_pipeline(kind, samples, sink, thread_tx, thread_stop, health_for_thread)
            })
            .map_err(|e| AudioError::DeviceStart(format!("spawn pipeline thread: {e}")))?;

        Ok(Self {
            stop,
            _capture: capture.handle,
            sample_tx,
            asr_worker,
            translate: translate_dispatcher,
            feeder,
            worker: Some(worker),
            health,
            started_at: Instant::now(),
            restart_budget,
        })
    }

    /// 翻译链路原位热切换（T03.5）：起新 dispatcher → feeder 换通道（释放旧 sender）→
    /// 停旧 dispatcher。音频/ASR 流不中断；切换瞬间在途 final 只上原文（可接受，D6 同口径）。
    /// 新引擎启动失败时返回 Err 且不动旧链路（调用方决定是否回滚 ASR-only）。
    pub fn swap_translate(
        &mut self,
        cfg: TranslateConfig,
        translate_sink: std::sync::Arc<dyn backpressure::TranslateSink>,
        engine_factory: backpressure::EngineFactory,
    ) -> Result<(), crate::translate::TranslateError> {
        // off 档：feeder 释放通道 → 停旧 dispatcher（模型卸载）
        if cfg.engine == EngineKind::Off {
            self.feeder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .disable();
            if let Some(mut old) = self.translate.take() {
                old.stop();
            }
            return Ok(());
        }
        // 先起新 dispatcher（失败不影响旧链路）
        let new_d = (engine_factory)(cfg.engine, translate_sink)?;
        let new_tx = new_d.new_feeder();
        // 先切换入口，新 final 立即走新引擎。随后旧调度器只排空已接受的任务。
        self.feeder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .swap(new_tx, cfg.source_lang, cfg.target_lang);
        // 旧 dispatcher 停止（排空在途；旧引擎线程退出释放权重）
        if let Some(mut old) = self.translate.take() {
            old.stop();
        }
        self.translate = Some(new_d);
        Ok(())
    }

    /// 请求停止（幂等；drop 时自动调用）
    pub fn stop(&mut self) {
        self.stop
            .store(true, std::sync::atomic::Ordering::Release);
        // 关闭采样转发端，让 ASR 侧（T02.5 起）也收到流结束
        self.sample_tx.take();
        // 停止向翻译入口发送新句。旧入口即使仍有副本，也会在调度器停止时关闭。
        self.feeder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disable();
        // 先停翻译（final 生产线程已停，排空在途句后线程链退出、权重释放）
        if let Some(mut t) = self.translate.take() {
            t.stop();
        }
        // 回收线程（200ms 轮询间隔 + 处理余量）
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        if let Some(w) = self.asr_worker.take() {
            let _ = w.join();
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn is_running(&self) -> bool {
        !self.stop.load(std::sync::atomic::Ordering::Acquire)
    }

    /// 健康快照（watchdog 巡检数据源）
    pub fn health(&self) -> Health {
        self.health
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 消耗一次重启预算；返回 false = 预算已耗尽（应停管道转 error 而不是继续重启）
    pub fn consume_restart_budget(&mut self) -> bool {
        if self.restart_budget == 0 {
            return false;
        }
        self.restart_budget -= 1;
        true
    }

    /// 翻译链路状态（translation_status 命令数据源；ASR-only 返回 None）
    pub fn translate_status(&self) -> Option<serde_json::Value> {
        self.translate.as_ref().map(|d| d.status_json())
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 管道主循环：消费 16k mono 采样 → 电平事件（节流）+ 心跳（5s）+ 下游分流
fn run_pipeline(
    kind: SourceKind,
    samples: SampleReceiver,
    sink: std::sync::Arc<dyn EventSink>,
    sample_tx: Option<mpsc::Sender<Vec<f32>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    health: std::sync::Arc<HealthSlot>,
) {
    let kind_label = match kind {
        SourceKind::System => "system",
        SourceKind::Mic => "mic",
    };
    log::info!("pipeline start: source={kind_label} rate={TARGET_RATE}");
    let mut level = level::LevelDetector::new();
    let mut last_heartbeat = Instant::now();
    let mut last_log = Instant::now();
    let mut total_frames: u64 = 0;

    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        // T03.5 修复：心跳统一节奏——不再只在空转分支发射（旧实现持续有声时
        // 永无心跳事件，watchdog 会误判停摆而盲目重启）
        // Iteration #20 修复：心跳同时写入 health.last_heartbeat——此前只发事件
        // 不写健康槽，heartbeat_stalled 谓词对 None 恒 false，watchdog 双条件
        // 永不满足、自动恢复物理失效（2h soak 零重启是"不可能重启"而非"健康"）
        if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            sink.heartbeat(HeartbeatPayload {
                ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                audio_seconds: level.audio_seconds(),
            });
            {
                let mut h = health.inner.lock().unwrap_or_else(|e| e.into_inner());
                h.last_heartbeat = Some(Instant::now());
            }
            last_heartbeat = Instant::now();
        }
        // 新帧到达即唤醒。仅断流时才等满 20ms，以便检查停止标志和心跳。
        match samples.recv_timeout(Duration::from_millis(20)) {
            Ok(_) if stop.load(std::sync::atomic::Ordering::Acquire) => break,
            Ok(chunk) => {
                total_frames += chunk.len() as u64;
                let current_level = level.push(&chunk, TARGET_RATE);
                {
                    // 音频到达：更新健康快照（watchdog 帧停滞判据）
                    let mut h = health.inner.lock().unwrap_or_else(|e| e.into_inner());
                    h.last_audio = Some(Instant::now());
                    h.audio_seconds = level.audio_seconds();
                }
                if let Some(lvl) = current_level {
                    sink.audio_level(AudioLevelPayload { level: lvl });
                }
                // 下游分流（T02.5 ASR 桥接管；Err = 下游关闭，忽略）
                if let Some(tx) = sample_tx.as_ref() {
                    let _ = tx.send(chunk);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if !stop.load(std::sync::atomic::Ordering::Acquire) {
                    sink.error(ErrorPayload {
                        code: "audio-stream-closed".into(),
                        user_hint: "音频设备连接已断开，请检查声音设备后重新开始。".into(),
                        detail: None,
                    });
                }
                log::info!("pipeline capture stream closed (source={kind_label})");
                break;
            }
        }
        // 验收日志：PCM 持续流出校验（每 10s 一条，16k f32 mono 速率）
        if last_log.elapsed() >= Duration::from_secs(10) {
            log::info!(
                "pipeline pcm: source={kind_label} rate={TARGET_RATE} fmt=f32 ch=1 frames={total_frames} (~{:.1}s) level={:.3}",
                total_frames as f64 / TARGET_RATE as f64,
                level.current_level()
            );
            last_log = Instant::now();
        }
    }
    {
        let mut h = health.inner.lock().unwrap_or_else(|e| e.into_inner());
        h.running = false;
    }
    log::info!(
        "pipeline exit: source={kind_label} frames={total_frames} (~{:.1}s)",
        total_frames as f64 / TARGET_RATE as f64
    );
}

/// ASR 消费主循环（T02.5）：16k mono 流 → Speech 桥 → partial/final 事件。
/// 会话续接：final 后/55s 无 final 时 tick 重建（见 asr/system.rs）。
/// T04 起 whisper 档分流到 asr/whisper.rs（VAD 分段 + 段推理，无 partial）。
fn run_asr(
    route: Recognition,
    samples: mpsc::Receiver<Vec<f32>>,
    sink: std::sync::Arc<dyn AsrSink>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ready: mpsc::SyncSender<Result<(), String>>,
) {
    let (locale,mode) = match route {
        Recognition::Service(service, language) =>
            return crate::asr::service::run(service, language, samples, sink, stop),
        Recognition::Whisper(path, language) =>
            return crate::asr::whisper::run_whisper_asr(path, language, samples, sink, stop, AsrMode::Whisper),
        Recognition::System(locale,mode) => (locale,mode),
    };
    log::info!("asr thread start: locale={locale} mode={}", mode.as_str());
    let mut engine = SystemSpeechEngine::new(&locale, mode, sink);
    if let Err(e) = engine.start_session() {
        log::error!("asr start_session failed: {e}");
        let _ = ready.send(Err(e.user_hint()));
        return;
    } else {
        if ready.send(Ok(())).is_err() { return; }
        log::info!("asr session started (locale={locale})");
    }

    let mut last_tick = Instant::now();
    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        // 每块音频 append；250ms 无音频也 tick（维护会话续接）
        match samples.recv_timeout(Duration::from_millis(250)) {
            Ok(chunk) => {
                if !chunk.is_empty() {
                    engine.append_audio(&chunk);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                log::info!("asr stream closed");
                break;
            }
        }
        if last_tick.elapsed() >= Duration::from_millis(250) {
            if !engine.tick() {
                last_tick = Instant::now();
                continue;
            }
            last_tick = Instant::now();
        }
    }
    engine.stop();
    log::info!("asr thread exit");
}

/// AppState 挂载的管道句柄（Mutex 保护启停互斥）
#[derive(Default)]
pub struct PipelineSlot {
    pub inner: Mutex<Option<Pipeline>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Capture;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc as StdArc;

    /// 测试事件汇：计数 + 最新值
    struct CountingSink {
        levels: AtomicUsize,
        beats: AtomicUsize,
        errors: AtomicUsize,
        partials: AtomicUsize,
        lines: AtomicUsize,
        last_level: std::sync::Mutex<Vec<f32>>,
    }

    impl EventSink for CountingSink {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.levels.fetch_add(1, Ordering::Relaxed);
            self.last_level.lock().unwrap().push(p.level);
        }
        fn heartbeat(&self, _p: HeartbeatPayload) {
            self.beats.fetch_add(1, Ordering::Relaxed);
        }
        fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
            self.partials.fetch_add(1, Ordering::Relaxed);
        }
        fn subtitle_line(&self, _p: SubtitleLinePayload) {
            self.lines.fetch_add(1, Ordering::Relaxed);
        }
        fn error(&self, _p: ErrorPayload) {
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 测试源：产出 1 秒 16k 交替静音/有声块后自然断流
    struct FakeSource {
        loud: bool,
    }

    impl AudioSource for FakeSource {
        fn kind(&self) -> SourceKind {
            SourceKind::System
        }
        fn start(&mut self) -> Result<Capture, AudioError> {
            let loud = self.loud;
            let (tx, rx) = mpsc::channel::<Vec<f32>>();
            thread::spawn(move || {
                for i in 0..10 {
                    let chunk: Vec<f32> = if loud && (3..8).contains(&i) {
                        // 有声块：0.5 幅度正弦
                        (0..TARGET_RATE / 10)
                            .map(|k| {
                                (k as f32 * 2.0 * std::f32::consts::PI * 440.0
                                    / TARGET_RATE as f32)
                                    .sin()
                                    * 0.5
                            })
                            .collect()
                    } else {
                        vec![0.0; TARGET_RATE / 10]
                    };
                    if tx.send(chunk).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                // tx drop → 断流
            });
            Ok(Capture {
                handle: CaptureHandle::new(StdArc::new(AtomicBool::new(false)), || {}),
                samples: rx,
            })
        }
    }

    #[test]
    fn pipeline_end_to_end_levels_and_downstream() {
        let sink = StdArc::new(CountingSink {
            levels: AtomicUsize::new(0),
            beats: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
            partials: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, _p: HeartbeatPayload) {
                self.0.beats.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
                self.0.partials.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_line(&self, _p: SubtitleLinePayload) {
                self.0.lines.fetch_add(1, Ordering::Relaxed);
            }
            fn error(&self, _p: ErrorPayload) {
                self.0.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut source = FakeSource { loud: true };
        let noop_translate_sink: StdArc<dyn backpressure::TranslateSink> =
            StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });
        let mut pipeline = Pipeline::start(
            &mut source,
            Box::new(S(s2)),
            None,
            None,
            noop_translate_sink,
            noop_factory,
        )
        .expect("pipeline start");
        assert!(pipeline.is_running());

        // 电平事件：至少收到有声窗口的非零电平（FakeSource 1s 断流后线程退出）
        // deadline 3s→6s：全量测试并行负载下机器偶发调度延迟（Run #7 遗留 P1），
        // 有声窗口必然出现只是检测点等待变慢——放宽观察窗不放松断言语义
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            let levels = sink.last_level.lock().unwrap().clone();
            if levels.iter().any(|&l| l > 0.05) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let levels = sink.last_level.lock().unwrap().clone();
        assert!(
            levels.iter().any(|&l| l > 0.05),
            "应有非零电平：{levels:?}"
        );

        pipeline.stop();
        assert!(!pipeline.is_running());
    }

    #[test]
    fn pipeline_silent_stream_no_crash() {
        let sink = StdArc::new(CountingSink {
            levels: AtomicUsize::new(0),
            beats: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
            partials: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, _p: HeartbeatPayload) {
                self.0.beats.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
                self.0.partials.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_line(&self, _p: SubtitleLinePayload) {
                self.0.lines.fetch_add(1, Ordering::Relaxed);
            }
            fn error(&self, _p: ErrorPayload) {
                self.0.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut source = FakeSource { loud: false };
        let noop_translate_sink: StdArc<dyn backpressure::TranslateSink> =
            StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });
        let mut pipeline = Pipeline::start(
            &mut source,
            Box::new(S(s2)),
            None,
            None,
            noop_translate_sink,
            noop_factory,
        )
        .expect("pipeline start");
        // 静音流跑完自动退出（FakeSource 断流）——不 panic 即通过
        pipeline.stop();
    }

    /// 翻译 sink 空实现（无翻译配置的管道测试用）
    struct NoopTranslateSink;

    impl backpressure::TranslateSink for NoopTranslateSink {
        fn subtitle_updated(&self, _p: crate::events::SubtitleUpdatedPayload) {}
        fn error(&self, _p: ErrorPayload) {}
        fn dropped(&self, _line_id: &str, _reason: &str) {}
    }

    // ===== T03.5 新增：watchdog / swap 热切换 =====

    /// 持续供帧源：secs 秒内每 50ms 供一块非零音频（验证有声流下心跳不消失）
    struct LongSource {
        secs: u64,
    }

    impl AudioSource for LongSource {
        fn kind(&self) -> SourceKind {
            SourceKind::System
        }
        fn start(&mut self) -> Result<Capture, AudioError> {
            let secs = self.secs;
            let (tx, rx) = mpsc::channel::<Vec<f32>>();
            thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(secs);
                while Instant::now() < deadline {
                    let chunk: Vec<f32> = vec![0.3; TARGET_RATE / 20];
                    if tx.send(chunk).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(45));
                }
                // tx drop → 断流
            });
            Ok(Capture {
                handle: CaptureHandle::new(StdArc::new(AtomicBool::new(false)), || {}),
                samples: rx,
            })
        }
    }

    #[test]
    fn heartbeat_during_active_stream() {
        // T03.5 修复验证：持续有声时心跳也必须照常发射（旧实现心跳在
        // 空转分支，有声流永不心跳 → watchdog 误判停摆）
        let sink = StdArc::new(CountingSink {
            levels: AtomicUsize::new(0),
            beats: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
            partials: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, _p: HeartbeatPayload) {
                self.0.beats.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
                self.0.partials.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_line(&self, _p: SubtitleLinePayload) {
                self.0.lines.fetch_add(1, Ordering::Relaxed);
            }
            fn error(&self, _p: ErrorPayload) {
                self.0.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut source = LongSource { secs: 12 };
        let noop_translate_sink: StdArc<dyn backpressure::TranslateSink> =
            StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });
        let mut pipeline = Pipeline::start(
            &mut source,
            Box::new(S(s2)),
            None,
            None,
            noop_translate_sink,
            noop_factory,
        )
        .expect("pipeline start");
        // 12s：至少应积累 2 个心跳（5s 间隔）
        thread::sleep(Duration::from_secs(12));
        pipeline.stop();
        let beats = sink.beats.load(Ordering::Relaxed);
        assert!(beats >= 2, "有声流下心跳不应消失：{beats} beats / 12s");
    }

    #[test]
    fn health_stall_predicates() {
        // 谓词语义：None = 从未发生，不判停（交给启动宽限）；Some 且超阈值 = 停滞
        let h = Health::default();
        assert!(!h.heartbeat_stalled(Duration::from_secs(15)));
        assert!(!h.audio_stalled(Duration::from_secs(15)));

        let ago = Instant::now() - Duration::from_secs(16);
        let h = Health {
            last_heartbeat: Some(ago),
            last_audio: Some(ago),
            ..Default::default()
        };
        assert!(h.heartbeat_stalled(Duration::from_secs(15)));
        assert!(h.audio_stalled(Duration::from_secs(15)));

        // 心跳停但音频仍在 → 音频谓词为 false（双停摆不满足，watchdog 不重启）
        let h = Health {
            last_heartbeat: Some(ago),
            last_audio: Some(Instant::now()),
            ..Default::default()
        };
        assert!(h.heartbeat_stalled(Duration::from_secs(15)), "心跳谓词独立判定");
        assert!(!h.audio_stalled(Duration::from_secs(15)));
    }

    #[test]
    fn pipeline_updates_health_on_audio() {
        let sink = StdArc::new(CountingSink {
            levels: AtomicUsize::new(0),
            beats: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
            partials: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, _p: HeartbeatPayload) {
                self.0.beats.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
                self.0.partials.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_line(&self, _p: SubtitleLinePayload) {
                self.0.lines.fetch_add(1, Ordering::Relaxed);
            }
            fn error(&self, _p: ErrorPayload) {
                self.0.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut source = FakeSource { loud: true };
        let noop_translate_sink: StdArc<dyn backpressure::TranslateSink> =
            StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });
        let mut pipeline = Pipeline::start(
            &mut source,
            Box::new(S(s2)),
            None,
            None,
            noop_translate_sink,
            noop_factory,
        )
        .expect("pipeline start");
        // 等音频到达（FakeSource 立刻开始供帧）
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if pipeline.health().last_audio.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            pipeline.health().last_audio.is_some(),
            "音频到达后应更新 health.last_audio"
        );
        assert!(pipeline.health().audio_seconds > 0.0);
        pipeline.stop();
        // 停止后 running=false
        let h = pipeline.health();
        assert!(!h.running, "stop 后 health.running 应置 false");
    }

    /// 翻译回填收集 sink（swap 测试用）
    struct CollectTranslateSink {
        updated: std::sync::Mutex<Vec<String>>,
    }

    impl backpressure::TranslateSink for CollectTranslateSink {
        fn subtitle_updated(&self, p: crate::events::SubtitleUpdatedPayload) {
            self.updated.lock().unwrap().push(format!("{}:{}", p.id, p.translated_text));
        }
        fn error(&self, _p: ErrorPayload) {}
        fn dropped(&self, _id: &str, _reason: &str) {}
    }

    fn echo_factory() -> backpressure::EngineFactory {
        // 真实 dispatcher + echo 引擎（验证换通道机制，不依赖 ASR/模型）
        Box::new(|_kind, sink| {
            Ok(backpressure::TranslateDispatcher::start(
                EngineKind::Embedded,
                sink,
                || {
                    Ok(crate::translate::tests_support::EchoTranslator {
                        calls: StdArc::new(AtomicUsize::new(0)),
                        delay: Duration::from_millis(5),
                    })
                },
            ))
        })
    }

    #[test]
    fn swap_translate_keeps_pipeline_alive() {
        // T03.5：翻译链路原位切换（换引擎 / off），音频/ASR 流不中断
        let concrete = StdArc::new(CollectTranslateSink {
            updated: std::sync::Mutex::new(vec![]),
        });
        let translate_sink: StdArc<dyn backpressure::TranslateSink> = concrete.clone();
        let mut source = LongSource { secs: 20 };
        let counting = StdArc::new(CountingSink {
            levels: AtomicUsize::new(0),
            beats: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
            partials: AtomicUsize::new(0),
            lines: AtomicUsize::new(0),
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let c2 = StdArc::clone(&counting);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, _p: HeartbeatPayload) {
                self.0.beats.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {
                self.0.partials.fetch_add(1, Ordering::Relaxed);
            }
            fn subtitle_line(&self, _p: SubtitleLinePayload) {
                self.0.lines.fetch_add(1, Ordering::Relaxed);
            }
            fn error(&self, _p: ErrorPayload) {
                self.0.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut pipeline = Pipeline::start(
            &mut source,
            Box::new(S(c2)),
            None,
            Some(TranslateConfig {
                engine: EngineKind::Embedded,
                source_lang: "en".into(),
                target_lang: "zh".into(),
            }),
            StdArc::clone(&translate_sink),
            echo_factory(),
        )
        .expect("pipeline start");

        let count = || concrete.updated.lock().unwrap().len();

        // 第一代 dispatcher：feeder 送句 → 回填
        {
            let feeder = pipeline.feeder.lock().unwrap();
            feeder.send("l1", "hello one");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while count() < 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(count(), 1, "第一代引擎应回填 1 句");

        // swap 到新引擎（模拟语言/引擎切换）：管道仍 running，新通道接续回填
        pipeline
            .swap_translate(
                TranslateConfig {
                    engine: EngineKind::Embedded,
                    source_lang: "zh".into(),
                    target_lang: "en".into(),
                },
                StdArc::clone(&translate_sink),
                echo_factory(),
            )
            .expect("swap");
        assert!(pipeline.is_running(), "swap 后管道应仍在运行");
        {
            let feeder = pipeline.feeder.lock().unwrap();
            feeder.send("l2", "hello two");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while count() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(count(), 2, "swap 后新引擎应接续回填");

        // swap off（ASR-only）：feeder 短路，送句无回填无 panic
        pipeline
            .swap_translate(
                TranslateConfig {
                    engine: EngineKind::Off,
                    source_lang: "zh".into(),
                    target_lang: "en".into(),
                },
                StdArc::clone(&translate_sink),
                Box::new(|_e, _s| Err(crate::translate::TranslateError::Cancelled)),
            )
            .expect("swap off");
        assert!(pipeline.is_running());
        {
            let feeder = pipeline.feeder.lock().unwrap();
            feeder.send("l3", "hello three");
        }
        thread::sleep(Duration::from_millis(500));
        assert_eq!(count(), 2, "off 档后不应有新回填");

        // 音频流仍在（swap 全程未断）：levels 持续增长
        let levels_before = counting.levels.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(500));
        assert!(
            counting.levels.load(Ordering::Relaxed) > levels_before,
            "swap 全程音频电平事件不应中断"
        );

        pipeline.stop();
    }

    #[test]
    fn restart_budget_semantics() {
        // 预算耗尽后 consume 返回 false（watchdog 停止风暴重启）
        let translate_sink: StdArc<dyn backpressure::TranslateSink> =
            StdArc::new(NoopTranslateSink);
        let mut source = FakeSource { loud: false };
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });
        let mut pipeline = Pipeline::start_with_budget(
            &mut source,
            Box::new(NoopEventSink),
            None,
            None,
            translate_sink,
            noop_factory,
            2,
        )
        .expect("pipeline start");
        assert!(pipeline.consume_restart_budget());
        assert!(pipeline.consume_restart_budget());
        assert!(!pipeline.consume_restart_budget(), "预算耗尽应返回 false");
        pipeline.stop();
    }

    /// 最小 EventSink（无断言，仅填充）
    struct NoopEventSink;
    impl EventSink for NoopEventSink {
        fn audio_level(&self, _p: AudioLevelPayload) {}
        fn heartbeat(&self, _p: HeartbeatPayload) {}
        fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
        fn subtitle_line(&self, _p: SubtitleLinePayload) {}
        fn error(&self, _p: ErrorPayload) {}
    }

    #[test]
    fn pipeline_forwards_spaced_pcm_and_stops_with_input_still_open() {
        let (input, samples) = mpsc::channel();
        let (forward, asr) = mpsc::channel();
        let stop = StdArc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let health = StdArc::new(HealthSlot::default());
        let worker_health = health.clone();
        let worker = thread::spawn(move || {
            run_pipeline(
                SourceKind::System,
                samples,
                StdArc::new(NoopEventSink),
                Some(forward),
                worker_stop,
                worker_health,
            )
        });

        // 模拟 16 kHz 音频每 10 ms 到达一块。只打印时延分布，避免用机器负载判定单测。
        let producer = thread::spawn(move || {
            let mut sent = Vec::new();
            for i in 0..48 {
                thread::sleep(Duration::from_millis(10));
                sent.push(Instant::now());
                input.send(vec![i as f32 / 48.0; 160]).unwrap();
            }
            (input, sent)
        });
        let mut received = Vec::new();
        for i in 0..48 {
            let pcm = asr.recv_timeout(Duration::from_secs(1)).unwrap();
            received.push(Instant::now());
            assert_eq!(pcm, [i as f32 / 48.0; 160]);
        }
        let (_open, sent) = producer.join().unwrap();
        stop.store(true, Ordering::Release);
        // 通道仍在，但停机不能无限等待下一帧。
        assert_eq!(
            asr.recv_timeout(Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        worker.join().unwrap();
        let mut latency: Vec<_> = received
            .iter()
            .zip(sent)
            .map(|(end, start)| *end - start)
            .collect();
        latency.sort_unstable();
        eprintln!(
            "48 PCM chunks, 10ms pace: p50={:?}, p95={:?}, max={:?}",
            latency[23], latency[45], latency[47]
        );
        let snapshot = health.inner.lock().unwrap();
        assert!(!snapshot.running);
        assert!(snapshot.last_audio.is_some());
        assert!((snapshot.audio_seconds - 0.48).abs() < 1e-6);
    }

    // ===== Iteration #20 新增：watchdog 故障注入（E-3 自动化）=====

    /// 可远程断流的供帧源：供帧线程持有 stop 信号，故障注入 = 置位信号但
    /// **不 drop sender**（模拟 tap IO 线程挂起/设备半死——流活着但没帧，
    /// 与拔设备/内核异常同特征）；恢复 = 重建新源。
    /// 对比 FakeSource/LongSource 的"自然断流"（sender drop → pipeline 线程
    /// 正常退出、running=false），半死态下 recv_timeout 超时后仍会检查心跳
    /// ——正是 watchdog 要救的场景。
    struct StallSource {
        signal: StdArc<AtomicBool>,
    }

    impl StallSource {
        fn new() -> Self {
            Self {
                signal: StdArc::new(AtomicBool::new(false)),
            }
        }
        /// 故障注入：供帧线程停止发送（sender 仍存活）
        fn stall(&self) {
            self.signal.store(true, Ordering::Release);
        }
    }

    impl AudioSource for StallSource {
        fn kind(&self) -> SourceKind {
            SourceKind::System
        }
        fn start(&mut self) -> Result<Capture, AudioError> {
            let signal = StdArc::clone(&self.signal);
            let (tx, rx) = mpsc::channel::<Vec<f32>>();
            thread::spawn(move || {
                loop {
                    if signal.load(Ordering::Acquire) {
                        // 半死：不发送也不 drop，线程挂起持有 sender
                        loop {
                            thread::sleep(Duration::from_secs(3600));
                        }
                    }
                    let chunk: Vec<f32> = vec![0.2; TARGET_RATE / 20];
                    if tx.send(chunk).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(45));
                }
            });
            Ok(Capture {
                handle: CaptureHandle::new(StdArc::new(AtomicBool::new(false)), || {}),
                samples: rx,
            })
        }
    }

    /// E-3 主场景（压缩时序 TEST_FAST：判停 3s / 宽限 1s / 心跳 5s→真实间隔不变）：
    /// 断流注入 → supervisor 模拟循环检测到双停滞 → Restart（重建管道）→
    /// 新管道健康（心跳恢复 + 帧恢复）→ 稳态不再动作。
    #[test]
    fn watchdog_recovers_from_stalled_stream() {
        use super::watchdog::{decide, WatchdogAction, WatchdogInput, WatchdogParams};

        // Box 装箱（Pipeline::start 接收 Box<dyn EventSink>）
        #[allow(dead_code)]
        struct BoxedSink;
        impl EventSink for BoxedSink {
            fn audio_level(&self, _p: AudioLevelPayload) {}
            fn heartbeat(&self, _p: HeartbeatPayload) {}
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
            fn subtitle_line(&self, _p: SubtitleLinePayload) {}
            fn error(&self, _p: ErrorPayload) {}
        }
        let translate_sink: StdArc<dyn backpressure::TranslateSink> = StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });

        let mut source = StallSource::new();
        let mut pipeline = Pipeline::start_with_budget(
            &mut source,
            Box::new(BoxedSink),
            None,
            None,
            translate_sink.clone(),
            noop_factory,
            2,
        )
        .expect("pipeline start");

        // 阶段 1：健康期（供帧正常），decide 应 None
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && pipeline.health().last_audio.is_none() {
            thread::sleep(Duration::from_millis(50));
        }
        assert!(pipeline.health().last_audio.is_some(), "应已收到音频帧");
        // 等首个心跳写槽（#20 修复点：心跳必须写 last_heartbeat）
        let deadline = Instant::now() + Duration::from_secs(HEARTBEAT_INTERVAL.as_secs() + 3);
        while Instant::now() < deadline && pipeline.health().last_heartbeat.is_none() {
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            pipeline.health().last_heartbeat.is_some(),
            "心跳应写入 health.last_heartbeat（Iteration #20 修复验证）"
        );
        let input = WatchdogInput {
            running: true,
            uptime: pipeline.uptime(),
            health: pipeline.health(),
            restart_budget: pipeline.restart_budget(),
        };
        assert_eq!(
            decide(&input, &WatchdogParams::TEST_FAST),
            WatchdogAction::None,
            "健康期不应动作"
        );

        // 阶段 2：故障注入（sender 挂起持有，流半死）
        source.stall();

        // 阶段 3：supervisor 模拟循环（巡检间隔压缩为 500ms）
        let params = WatchdogParams::TEST_FAST;
        let stalled_at = Instant::now();
        let mut detected: Option<Instant> = None;
        let mut rebuilt = false;
        let mut rebuilt_count = 0usize;
        while Instant::now() < stalled_at + Duration::from_secs(15) {
            thread::sleep(Duration::from_millis(500));
            let mut slot_guard = None;
            // 模拟 supervisor：决策 →（Restart）重建
            let input = WatchdogInput {
                running: true,
                uptime: pipeline.uptime(),
                health: pipeline.health(),
                restart_budget: pipeline.restart_budget(),
            };
            match decide(&input, &params) {
                WatchdogAction::None => {}
                WatchdogAction::Restart => {
                    detected = Some(Instant::now());
                    assert!(
                        pipeline.consume_restart_budget(),
                        "预算 2 应可消费"
                    );
                    // supervisor 重建：新源（旧源已 stall 无法复用）；
                    // 预算继承（Iteration #20：传余量而非重置——与 commands 层
                    // start_pipeline_locked(inherited) 语义一致）
                    let inherited = pipeline.restart_budget();
                    pipeline.stop();
                    let mut fresh = StallSource::new();
                    let translate_sink2: StdArc<dyn backpressure::TranslateSink> =
                        StdArc::new(NoopTranslateSink);
                    let noop_factory2: backpressure::EngineFactory = Box::new(|_e, _s| {
                        Err(crate::translate::TranslateError::Cancelled)
                    });
                    let p2 = Pipeline::start_with_budget(
                        &mut fresh,
                        Box::new(BoxedSink),
                        None,
                        None,
                        translate_sink2,
                        noop_factory2,
                        inherited,
                    )
                    .expect("rebuild");
                    // 新旧管道换位：旧 Pipeline 已 stop，用新管道接替变量
                    slot_guard = Some(p2);
                    rebuilt = true;
                    rebuilt_count += 1;
                }
                WatchdogAction::GiveUp => panic!("预算未耗尽不应 GiveUp"),
            }
            if let Some(p2) = slot_guard.take() {
                // 等待新管道健康后再交接（避免 uptime 清零导致后续 decide 走宽限）
                let deadline = Instant::now() + Duration::from_secs(HEARTBEAT_INTERVAL.as_secs() + 3);
                while Instant::now() < deadline && p2.health().last_heartbeat.is_none() {
                    thread::sleep(Duration::from_millis(50));
                }
                pipeline = p2;
            }
            if rebuilt {
                break; // 重建完成即本场景通过（稳态见下一测试）
            }
        }
        let detected =
            detected.expect("15s 内应检测到停摆并执行 Restart（E-3 验收口径）");
        let recover_secs = detected.duration_since(stalled_at).as_secs_f64();
        // 检测时序：判停 3s + 巡检粒度 500ms + 供帧中断感知余量 → <6s
        assert!(
            recover_secs < 6.0,
            "断流→Restart 应 <6s（TEST_FAST 参数）：{recover_secs:.2}s"
        );
        assert!(rebuilt);
        assert_eq!(rebuilt_count, 1);

        // 阶段 4：重建后健康恢复——新管道心跳/帧恢复，decide 回 None
        let deadline = Instant::now() + Duration::from_secs(HEARTBEAT_INTERVAL.as_secs() + 3);
        while Instant::now() < deadline && pipeline.health().last_heartbeat.is_none() {
            thread::sleep(Duration::from_millis(50));
        }
        let h = pipeline.health();
        assert!(h.last_heartbeat.is_some(), "重建后心跳应恢复");
        assert!(h.last_audio.is_some(), "重建后音频帧应恢复");
        let input = WatchdogInput {
            running: true,
            uptime: pipeline.uptime(),
            health: pipeline.health(),
            restart_budget: pipeline.restart_budget(),
        };
        assert_eq!(
            decide(&input, &params),
            WatchdogAction::None,
            "重建健康后不应再动作"
        );

        pipeline.stop();
    }

    /// E-3 补充：预算耗尽 → GiveUp 路径（持续故障下 3 次重启烧完预算后停摆上报）
    #[test]
    fn watchdog_gives_up_after_budget_exhausted() {
        use super::watchdog::{decide, WatchdogAction, WatchdogInput, WatchdogParams};

        struct BoxedSink;
        impl EventSink for BoxedSink {
            fn audio_level(&self, _p: AudioLevelPayload) {}
            fn heartbeat(&self, _p: HeartbeatPayload) {}
            fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
            fn subtitle_line(&self, _p: SubtitleLinePayload) {}
            fn error(&self, _p: ErrorPayload) {}
        }

        let translate_sink: StdArc<dyn backpressure::TranslateSink> = StdArc::new(NoopTranslateSink);
        let noop_factory: backpressure::EngineFactory = Box::new(|_e, _s| {
            Err(crate::translate::TranslateError::Cancelled)
        });

        // 持续故障源：启动即供帧 1s 后永久半死（每次重建都一样）
        struct AlwaysStallSource;
        impl AudioSource for AlwaysStallSource {
            fn kind(&self) -> SourceKind {
                SourceKind::System
            }
            fn start(&mut self) -> Result<Capture, AudioError> {
                let (tx, rx) = mpsc::channel::<Vec<f32>>();
                thread::spawn(move || {
                    // 先正常供帧 ~1.2s（跑过宽限 1s），然后挂起持有 sender
                    for _ in 0..24 {
                        let chunk: Vec<f32> = vec![0.2; TARGET_RATE / 20];
                        if tx.send(chunk).is_err() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                    loop {
                        thread::sleep(Duration::from_secs(3600));
                    }
                });
                Ok(Capture {
                    handle: CaptureHandle::new(StdArc::new(AtomicBool::new(false)), || {}),
                    samples: rx,
                })
            }
        }

        let mut source = AlwaysStallSource;
        let mut pipeline = Pipeline::start_with_budget(
            &mut source,
            Box::new(BoxedSink),
            None,
            None,
            translate_sink,
            noop_factory,
            2,
        )
        .expect("pipeline start");

        // supervisor 模拟循环：跑完整生命周期直到停摆
        let params = WatchdogParams::TEST_FAST;
        let started = Instant::now();
        let mut restarts = 0u32;
        let mut gave_up_at: Option<Instant> = None;
        while Instant::now() < started + Duration::from_secs(120) {
            thread::sleep(Duration::from_millis(500));
            let input = WatchdogInput {
                running: true,
                uptime: pipeline.uptime(),
                health: pipeline.health(),
                restart_budget: pipeline.restart_budget(),
            };
            match decide(&input, &params) {
                WatchdogAction::None => {}
                WatchdogAction::Restart => {
                    assert!(pipeline.consume_restart_budget());
                    // 预算继承（Iteration #20 根因修复验证：不重置才能走到 GiveUp）
                    let inherited = pipeline.restart_budget();
                    pipeline.stop();
                    let translate_sink2: StdArc<dyn backpressure::TranslateSink> =
                        StdArc::new(NoopTranslateSink);
                    let noop_factory2: backpressure::EngineFactory = Box::new(|_e, _s| {
                        Err(crate::translate::TranslateError::Cancelled)
                    });
                    let mut fresh = AlwaysStallSource;
                    pipeline = Pipeline::start_with_budget(
                        &mut fresh,
                        Box::new(BoxedSink),
                        None,
                        None,
                        translate_sink2,
                        noop_factory2,
                        inherited,
                    )
                    .expect("rebuild");
                    restarts += 1;
                }
                WatchdogAction::GiveUp => {
                    pipeline.stop();
                    gave_up_at = Some(Instant::now());
                    break;
                }
            }
        }

        let gave_up_at = gave_up_at.expect("持续故障下最终应 GiveUp（预算防风暴语义）");
        // 时序：每次重启周期 ≈ 宽限 1s + 判停 3s + 巡检粒度，2 档预算 → ~2 周期
        let total = gave_up_at.duration_since(started).as_secs_f64();
        assert!(restarts >= 2, "应至少经历 2 次重启才耗尽预算：{restarts}");
        assert!(
            total < 60.0,
            "TEST_FAST 参数下完整故障生命周期应 <60s：{total:.1}s（restarts={restarts}）"
        );
        assert!(!pipeline.is_running(), "GiveUp 后管道应已停止");
    }
}
