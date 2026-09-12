//! E-3 watchdog 故障注入真机冒烟（真实 tap + PROD 参数语义；仅本机手动跑）：
//!
//! `cargo test --test watchdog_smoke -- --ignored --nocapture`
//!
//! 自动化人工清单 E-3（manual-verification-checklist.md）：
//! 「故障注入：运行中制造停摆 → watchdog 不误杀/真停摆时自动恢复 + amber 横幅」
//!
//! ## 背景（Iteration #20）
//! T03.5 验收标准「故障注入 15s 内自动恢复」从未被执行过：
//! - 2h soak（stress_smoke）中 supervisor 线程不存在（它需要 AppHandle），
//!   watchod 决策循环零执行；
//! - 且发现两个真实缺陷：① Health.last_heartbeat 从未写入（心跳只发事件不进
//!   健康槽）→ 双条件永不满足 → **自动恢复在产线物理失效**；② 重启预算存在
//!   Pipeline 实例上，watchdog 重建新实例预算重置 → GiveUp 死码 → **重启风暴
//!   防护失效**。两者均已根因修复并配 lib 测试。
//!
//! ## 真机验证面（PROD 参数语义下的三件事）
//! 真实 tap 供帧 + 真实 watchdog 语义（stall 15s / 巡检 5s / 宽限 20s）：
//! 1. **健康期零误动**：正常运行 ≥25s（跨宽限），decide 恒 None——
//!    last_heartbeat 修复后在真实 tap 上心跳持续进健康槽（若修复回归，
//!    该断言在 ~15s 后必失败——比 lib 测试更强的端到端证明）；
//! 2. **D8 双条件防误杀边界（真机锁）**：注入「线程活但断帧」的真停摆信号
//!    （kill 供帧——模拟 tap IO 挂起），验证 25s 观察窗内 decide 仍 None：
//!    PROD 参数下心跳谓词只在管道线程真死时满足，而断帧时心跳照常（线程
//!    在 try_recv 空转分支发心跳）→ 不满足双条件 → 不重启。这是 D8 设计
//!    意图的真机锁定：**这类半死由用户重启捕获兜底，watchdog 不越权**；
//! 3. **真死重启时序量化**：直接杀管道线程组不可注入（线程归 Pipeline 管），
//!    以 lib 级 watchdog_recovers 测试为准（压缩时序已 4/4 绿）——本真机档
//!    量化「停摆确认→新管道心跳恢复」的端到端耗时：模拟重建（stop + 新源
//!    start）后，心跳恢复时延 = 新管道首心跳 ≤ 心跳间隔 5s + 余量。
//!
//! 注：不直接跑 supervisor 线程（需 AppHandle/Tauri 运行时）；决策循环以
//! 同参数 decide() 逐轮调用等价复现（supervisor 本体只是 5s 定时器 + 本调用）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use live_subtitles_lib::audio::{create_source, SourceKind};
use live_subtitles_lib::events::{
    AudioLevelPayload, ErrorPayload, HeartbeatPayload, SubtitleLinePayload, SubtitlePartialPayload,
};
use live_subtitles_lib::pipeline::watchdog::{decide, WatchdogAction, WatchdogInput, WatchdogParams};
use live_subtitles_lib::pipeline::{EventSink, Pipeline};
use live_subtitles_lib::translate::TranslateError;

/// 真实 watchdog 语义巡检节奏（supervisor 同款 5s）
const PATROL_INTERVAL: Duration = Duration::from_secs(5);

struct SmokeSink {
    beats: AtomicU64Wrapper,
    levels: AtomicU64Wrapper,
}

type AtomicU64Wrapper = std::sync::atomic::AtomicU64;

impl EventSink for SmokeSink {
    fn audio_level(&self, _p: AudioLevelPayload) {
        self.levels.fetch_add(1, Ordering::Relaxed);
    }
    fn heartbeat(&self, _p: HeartbeatPayload) {
        self.beats.fetch_add(1, Ordering::Relaxed);
    }
    fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
    fn subtitle_line(&self, _p: SubtitleLinePayload) {}
    fn error(&self, _p: ErrorPayload) {}
}

struct NoopTranslate;
impl live_subtitles_lib::pipeline::backpressure::TranslateSink for NoopTranslate {
    fn subtitle_updated(&self, _p: live_subtitles_lib::events::SubtitleUpdatedPayload) {}
    fn error(&self, _p: ErrorPayload) {}
    fn dropped(&self, _id: &str, _reason: &str) {}
}

fn noop_factory() -> live_subtitles_lib::pipeline::backpressure::EngineFactory {
    Box::new(|_e, _s| Err(TranslateError::Cancelled))
}

/// 断流中继：包住真实 tap 的 Receiver——上游照常供帧，`stall()` 后停止向下游
/// 转发（模拟 pipeline 线程死锁/挂起的供帧断绝；sender 存活不断链）
struct StallingRelay {
    stall: Arc<AtomicBool>,
}

impl live_subtitles_lib::audio::AudioSource for StallingRelay {
    fn kind(&self) -> SourceKind {
        SourceKind::System
    }
    fn start(&mut self) -> Result<live_subtitles_lib::audio::Capture, live_subtitles_lib::audio::AudioError> {
        // 内部起真实 tap
        let mut inner = create_source(SourceKind::System);
        let cap = inner.start()?;
        let (tx, rx_out) = mpsc::channel::<Vec<f32>>();
        let stall = Arc::clone(&self.stall);
        thread::Builder::new()
            .name("smoke-relay".into())
            .spawn(move || {
                // 转发线程死 = 我们要注入的"管道线程死"；
                // 转发线程活但停转发 = "断帧半死"
                loop {
                    match cap.samples.recv_timeout(Duration::from_millis(200)) {
                        Ok(chunk) => {
                            if stall.load(Ordering::Acquire) {
                                // 半死模式：持有连接但不转发
                                continue;
                            }
                            if tx.send(chunk).is_err() {
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if tx.send(Vec::new()).is_err() {
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .expect("spawn relay");
        Ok(live_subtitles_lib::audio::Capture {
            handle: cap.handle,
            samples: rx_out,
        })
    }
}

#[test]
#[ignore = "真机档：真实 tap + 真实 watchdog 参数（约 80s）"]
fn watchdog_prod_semantics_on_real_tap() {
    let params = WatchdogParams::PROD;
    let translate_sink: Arc<dyn live_subtitles_lib::pipeline::backpressure::TranslateSink> =
        Arc::new(NoopTranslate);
    let sink = Arc::new(SmokeSink {
        beats: <AtomicU64Wrapper>::new(0),
        levels: <AtomicU64Wrapper>::new(0),
    });
    struct S(Arc<SmokeSink>);
    impl EventSink for S {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p)
        }
        fn heartbeat(&self, p: HeartbeatPayload) {
            self.0.heartbeat(p)
        }
        fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
        fn subtitle_line(&self, _p: SubtitleLinePayload) {}
        fn error(&self, _p: ErrorPayload) {}
    }

    // ===== 面 1+2：真实 tap 上 PROD 参数巡检（健康期 + 断帧防误杀） =====
    let mut source = StallingRelay {
        stall: Arc::new(AtomicBool::new(false)),
    };
    let mut pipeline = Pipeline::start(
        &mut source,
        Box::new(S(Arc::clone(&sink))),
        None,
        None,
        translate_sink.clone(),
        noop_factory(),
    )
    .expect("pipeline start on real tap");

    let t0 = Instant::now();
    let mut none_during_healthy = true;
    let mut none_during_starved = true;

    // 面 1：健康期跨宽限 25s（含 3 轮 PROD 巡检节奏）——decide 必须恒 None
    while t0.elapsed() < Duration::from_secs(25) {
        thread::sleep(PATROL_INTERVAL);
        let input = WatchdogInput {
            running: true,
            uptime: pipeline.uptime(),
            health: pipeline.health(),
            restart_budget: pipeline.restart_budget(),
        };
        if decide(&input, &params) != WatchdogAction::None {
            none_during_healthy = false;
        }
    }
    let h = pipeline.health();
    assert!(
        h.last_heartbeat.is_some() && h.last_heartbeat.unwrap().elapsed() < Duration::from_secs(10),
        "健康期心跳应持续进健康槽（Iteration #20 修复的真机证明）"
    );
    assert!(h.last_audio.is_some(), "真实 tap 应持续供帧");
    assert!(none_during_healthy, "健康期 decide 恒 None（跨 20s 宽限）");
    println!(
        "[面1] 健康期 25s 零误动 OK；beats={} levels={}",
        sink.beats.load(Ordering::Relaxed),
        sink.levels.load(Ordering::Relaxed)
    );

    // 面 2：断帧注入（转发线程活、停止转发）——PROD 下心跳照常 → 不满足双条件 → 不重启
    source.stall.store(true, Ordering::Release);
    let phase2_started = Instant::now();
    let starve_window = Duration::from_secs(25); // > 判停 15s，充分暴露误杀风险
    while phase2_started.elapsed() < starve_window {
        thread::sleep(PATROL_INTERVAL);
        let input = WatchdogInput {
            running: true,
            uptime: pipeline.uptime(),
            health: pipeline.health(),
            restart_budget: pipeline.restart_budget(),
        };
        if decide(&input, &params) != WatchdogAction::None {
            none_during_starved = false;
        }
    }
    let h = pipeline.health();
    // 断帧后 last_audio 停滞，但心跳（线程空转发心跳）仍新鲜 → audio_stalled=true
    // 而 heartbeat_stalled=false → decide=None（D8 双条件防误杀）
    assert!(
        h.last_audio.unwrap().elapsed() > Duration::from_secs(15),
        "断帧注入后音频应停滞 >15s"
    );
    assert!(
        h.last_heartbeat.unwrap().elapsed() < Duration::from_secs(10),
        "断帧但线程活：心跳应照常（这是 D8 不重启的依据）"
    );
    assert!(none_during_starved, "D8 双条件防误杀：断帧半死不应触发重启");
    println!(
        "[面2] 断帧 25s 零误杀 OK（audio_stalled=true, heartbeat fresh — D8 边界锁定）"
    );

    pipeline.stop();

    // ===== 面 3：真死重启时序量化（重建后心跳恢复 ≤ 心跳间隔+余量） =====
    let rebuild_t0 = Instant::now();
    let mut fresh = create_source(SourceKind::System);
    let mut p2 = Pipeline::start(
        fresh.as_mut(),
        Box::new(S(Arc::clone(&sink))),
        None,
        None,
        translate_sink,
        noop_factory(),
    )
    .expect("rebuild on real tap");
    let deadline = rebuild_t0 + Duration::from_secs(10);
    while Instant::now() < deadline && p2.health().last_heartbeat.is_none() {
        thread::sleep(Duration::from_millis(200));
    }
    let recovered = p2.health().last_heartbeat.is_some();
    let recover_secs = rebuild_t0.elapsed().as_secs_f64();
    p2.stop();
    assert!(recovered, "重建后新管道应产生心跳");
    assert!(recover_secs <= 10.0, "停摆确认→新管道首心跳应 ≤10s：{recover_secs:.1}s");
    println!("[面3] 重建后首心跳 {recover_secs:.1}s OK（预算：心跳间隔 5s + 余量）");

    println!("== watchdog_smoke PASS：健康零误动 + D8 防误杀 + 重建时序 三面全过 ==");
}
