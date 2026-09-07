//! 管道编排（T02 范围：音频捕获 → 电平事件 → 下游采样流；
//! T02.5 起 ASR 桥接管采样流：partial/final → subtitle 事件；
//! T03 起翻译 dispatcher 接管 final：译文回填 subtitle-updated；
//! T03.5 补 watchdog/自动恢复）。

pub mod backpressure;
pub mod level;

use std::sync::mpsc::TryRecvError;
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
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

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

/// 翻译配置（T03）：Pipeline::start 参数
#[derive(Clone)]
pub struct TranslateConfig {
    pub engine: EngineKind,
    pub target_lang: String,
}

fn asr_error_payload(e: &AsrError) -> ErrorPayload {
    ErrorPayload {
        code: e.code().to_string(),
        user_hint: e.user_hint(),
        detail: Some(e.to_string()),
    }
}

/// ASR → 事件转发（管道线程持有；Speech 框架线程回调进入此 sink）
struct AsrEventSink {
    sink: std::sync::Arc<dyn EventSink>,
    /// partial 节流：上次发出时间
    last_partial: Mutex<Instant>,
    /// 上次 partial 文本（去重）
    last_partial_text: Mutex<String>,
    /// 翻译入队（T03：final → 翻译 dispatcher；None = ASR-only）
    translate: Option<(mpsc::Sender<TranslationRequest>, String)>,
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
    }

    fn final_result(&self, text: &str) {
        let id = ulid::Ulid::new().to_string();
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.sink.subtitle_line(SubtitleLinePayload {
            id: id.clone(),
            ts,
            source_text: text.to_string(),
            translated_text: None,
        });
        // T03：final 送翻译（off 档时 translate=None 短路）
        if let Some((tx, lang)) = self.translate.as_ref() {
            if !text.trim().is_empty() {
                let _ = tx.send(TranslationRequest {
                    line_id: id,
                    text: text.to_string(),
                    target_lang: lang.clone(),
                });
            }
        }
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
    /// 管道线程 JoinHandle（stop 后短暂等待回收）
    worker: Option<thread::JoinHandle<()>>,
    started_at: Instant,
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
        let kind = source.kind();
        let capture = source.start()?;
        let samples = capture.samples;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // 下游事件汇共享给两个线程（电平/心跳线程 + ASR 消费线程）
        let sink = std::sync::Arc::from(sink);

        // 翻译 dispatcher（T03）：embedded / ollama 档启动（off 档 None——final 短路不送翻译）
        let (translate_tx, translate_dispatcher) = match &translate {
            Some(cfg) if cfg.engine != EngineKind::Off => {
                let d = (engine_factory)(cfg.engine, translate_sink)
                    .map_err(|e| AudioError::DeviceStart(format!("translate dispatcher: {e}")))?;
                // dispatcher 内部队列入口——通过内部通道转发（保持 AsrEventSink 解耦）
                let tx = d.new_feeder();
                (Some(tx), Some(d))
            }
            _ => (None, None),
        };

        // ASR 消费线程（T02.5）：16k mono 流 → Speech 桥 → partial/final 事件
        let (sample_tx, asr_worker) = if let Some((locale, mode)) = asr {
            let (tx, rx) = mpsc::channel::<Vec<f32>>();
            let thread_stop = std::sync::Arc::clone(&stop);
            let asr_sink: std::sync::Arc<dyn AsrSink> = std::sync::Arc::new(AsrEventSink {
                sink: std::sync::Arc::clone(&sink),
                last_partial: Mutex::new(Instant::now() - PARTIAL_THROTTLE),
                last_partial_text: Mutex::new(String::new()),
                translate: translate_tx.map(|tx| {
                    (
                        tx,
                        translate.as_ref().map(|c| c.target_lang.clone()).unwrap_or_default(),
                    )
                }),
            });
            let worker = thread::Builder::new()
                .name("ls-asr".into())
                .spawn(move || run_asr(locale, mode, rx, asr_sink, thread_stop))
                .map_err(|e| AudioError::DeviceStart(format!("spawn asr thread: {e}")))?;
            (Some(tx), Some(worker))
        } else {
            (None, None)
        };

        // 电平/心跳线程：消费捕获流并转发给 ASR（sample_tx）
        let thread_stop = std::sync::Arc::clone(&stop);
        let thread_tx = sample_tx.clone();
        let worker = thread::Builder::new()
            .name("ls-pipeline".into())
            .spawn(move || {
                run_pipeline(kind, samples, sink, thread_tx, thread_stop)
            })
            .map_err(|e| AudioError::DeviceStart(format!("spawn pipeline thread: {e}")))?;

        Ok(Self {
            stop,
            _capture: capture.handle,
            sample_tx,
            asr_worker,
            translate: translate_dispatcher,
            worker: Some(worker),
            started_at: Instant::now(),
        })
    }

    /// 请求停止（幂等；drop 时自动调用）
    pub fn stop(&mut self) {
        self.stop
            .store(true, std::sync::atomic::Ordering::Release);
        // 关闭采样转发端，让 ASR 侧（T02.5 起）也收到流结束
        self.sample_tx.take();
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
        match samples.try_recv() {
            Ok(chunk) => {
                total_frames += chunk.len() as u64;
                if let Some(lvl) = level.push(&chunk, TARGET_RATE) {
                    sink.audio_level(AudioLevelPayload { level: lvl });
                }
                // 下游分流（T02.5 ASR 桥接管；Err = 下游关闭，忽略）
                if let Some(tx) = sample_tx.as_ref() {
                    let _ = tx.send(chunk);
                }
            }
            Err(TryRecvError::Empty) => {
                // 无数据：检查心跳节奏后小睡，避免空转
                if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
                    sink.heartbeat(HeartbeatPayload {
                        ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                        audio_seconds: level.audio_seconds(),
                    });
                    last_heartbeat = Instant::now();
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(TryRecvError::Disconnected) => {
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
    log::info!(
        "pipeline exit: source={kind_label} frames={total_frames} (~{:.1}s)",
        total_frames as f64 / TARGET_RATE as f64
    );
}

/// ASR 消费主循环（T02.5）：16k mono 流 → Speech 桥 → partial/final 事件。
/// 会话续接：final 后/55s 无 final 时 tick 重建（见 asr/system.rs）。
fn run_asr(
    locale: String,
    mode: AsrMode,
    samples: mpsc::Receiver<Vec<f32>>,
    sink: std::sync::Arc<dyn AsrSink>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    log::info!("asr thread start: locale={locale} mode={}", mode.as_str());
    let mut engine = SystemSpeechEngine::new(&locale, mode, sink);
    if let Err(e) = engine.start_session() {
        // 启动失败（未授权/语言不支持）：上报一次错误后静默等待 stop/断流退出
        log::error!("asr start_session failed: {e}");
        engine.report_start_error(&e);
    } else {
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
                // start_session 失败后的停摆态：等待 stop（不再刷错误）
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
                    let chunk: Vec<f32> = if loud && i >= 3 && i < 8 {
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
        let deadline = Instant::now() + Duration::from_secs(3);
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
}
