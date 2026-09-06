//! 管道编排（T02 范围：音频捕获 → 电平事件 → 下游采样流；
//! T02.5 接 ASR 桥、T03 接翻译、T03.5 补 watchdog/自动恢复）。

pub mod level;

use std::sync::mpsc::TryRecvError;
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{AudioError, AudioSource, CaptureHandle, SourceKind, SampleReceiver, TARGET_RATE};
use crate::events::{AudioLevelPayload, ErrorPayload, HeartbeatPayload};

/// 心跳间隔（架构 D8：每 5s）
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

/// 事件出口（Tauri AppHandle 的事件转发闭包，避免 pipeline 直接依赖 tauri 类型）
pub trait EventSink: Send {
    fn audio_level(&self, payload: AudioLevelPayload);
    fn heartbeat(&self, payload: HeartbeatPayload);
    fn error(&self, payload: ErrorPayload);
}

/// 运行中的管道（音频源 + 分发线程）
pub struct Pipeline {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 捕获句柄（Drop 自动停设备）
    _capture: CaptureHandle,
    /// 16k mono 采样流转发端（T02.5 ASR 桥从这里接）
    sample_tx: Option<mpsc::Sender<Vec<f32>>>,
    /// 管道线程 JoinHandle（stop 后短暂等待回收）
    worker: Option<thread::JoinHandle<()>>,
    started_at: Instant,
}

impl Pipeline {
    /// 启动管道：捕获 → resample（源内完成）→ 电平/心跳事件 + 采样分流
    pub fn start(
        source: &mut dyn AudioSource,
        sink: Box<dyn EventSink + Send + 'static>,
        sample_tx: Option<mpsc::Sender<Vec<f32>>>,
    ) -> Result<Self, AudioError> {
        let kind = source.kind();
        let capture = source.start()?;
        let samples = capture.samples;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = std::sync::Arc::clone(&stop);
        // sample_tx 克隆一份进线程（Sender 可克隆；stop() 时本端 take 关闭，
        // 线程端随断流自然结束，ASR 侧收到 Disconnected）
        let thread_tx = sample_tx.clone();
        let worker = thread::Builder::new()
            .name("ls-pipeline".into())
            .spawn(move || run_pipeline(kind, samples, sink, thread_tx, thread_stop))
            .map_err(|e| AudioError::DeviceStart(format!("spawn pipeline thread: {e}")))?;

        Ok(Self {
            stop,
            _capture: capture.handle,
            sample_tx,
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
        // 回收线程（200ms 轮询间隔 + 处理余量）
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn is_running(&self) -> bool {
        !self.stop.load(std::sync::atomic::Ordering::Acquire)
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
    sink: Box<dyn EventSink + Send>,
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
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, p: HeartbeatPayload) {
                self.0.heartbeat(p)
            }
            fn error(&self, p: ErrorPayload) {
                self.0.error(p)
            }
        }
        let (sample_tx, sample_rx) = mpsc::channel::<Vec<f32>>();
        let mut source = FakeSource { loud: true };
        let mut pipeline = Pipeline::start(&mut source, Box::new(S(s2)), Some(sample_tx))
            .expect("pipeline start");
        assert!(pipeline.is_running());

        // 下游分流帧：10 块 × 1600 = 16000 帧（1 秒）
        let mut frames = 0usize;
        while let Ok(chunk) = sample_rx.recv_timeout(Duration::from_secs(2)) {
            frames += chunk.len();
        }
        assert!(frames >= TARGET_RATE, "frames={frames}");

        // 电平事件：至少收到有声窗口的非零电平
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
            last_level: std::sync::Mutex::new(Vec::new()),
        });
        let s2 = StdArc::clone(&sink);
        struct S(StdArc<CountingSink>);
        impl EventSink for S {
            fn audio_level(&self, p: AudioLevelPayload) {
                self.0.audio_level(p)
            }
            fn heartbeat(&self, p: HeartbeatPayload) {
                self.0.heartbeat(p)
            }
            fn error(&self, p: ErrorPayload) {
                self.0.error(p)
            }
        }
        let mut source = FakeSource { loud: false };
        let mut pipeline = Pipeline::start(&mut source, Box::new(S(s2)), None)
            .expect("pipeline start");
        // 静音流跑完自动退出（FakeSource 断流）——不 panic 即通过
        pipeline.stop();
    }
}
