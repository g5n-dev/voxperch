//! T04 whisper 模型下载链路 + ASR 双档切换时效真机冒烟（真实网络 + 真实 tap；仅本机手动跑）：
//!
//! `cargo test --test download_smoke -- --ignored --nocapture`
//!
//! 自动化人工清单 G-1/G-2/G-3/G-5（manual-verification-checklist.md）：
//! - G-1/G-2：模型卡 → 下载按钮 → 进度条推进（设置页 UI 之外的引擎层等价链路：
//!   start_download 真实下载 147MB + DownloadProgress 事件流）
//! - G-3：断点续传实测——中途取消（.part 保留）→ 重启下载从断点继续而非从 0
//! - G-5：运行中系统档 ↔ whisper 档切换 ≤10s 生效、音频流不断
//!
//! 之所以此前是空洞：Iteration #7 用 /tmp 下手工副本测了加载与 RTF，
//! 下载器（curl -C - 断点续传 + 尺寸/SHA256 双校验）从未真实跑过；
//! 本机 /tmp/ls-whisper-smoke 已被清理，正好走产线路径补全。
//!
//! 模型落位：真实 app data 目录（~/Library/Application Support/com.frank.live-subtitles/models/）
//! ——与 .app 产线语义一致（whisper_models_dir(app) 的实际指向），下载完成后
//! 用户点 .app 设置页「下载」会秒过（幂等校验路径），不留脏状态。
//!
//! 验收面：
//! 1. 进度单调性：DownloadProgress.downloaded 严格不减、fraction ∈ [0,1]
//! 2. 取消保留 .part：cancel 后 .part 存在且 size > 0（续传前提）
//! 3. 断点续传：重启下载 downloaded 起点等于取消时 .part 大小（非 0 重来）
//! 4. 完成校验：model_ready == true（尺寸精确 + SHA256 双重校验内部完成）
//! 5. G-5 时效：tap 运行中启 whisper 档管道，模型加载 + 首个 audio-level 事件 ≤10s
//! 6. 切换周期：stop → 重建 whisper 档管道完整周期 ≤10s（热缓存）

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use live_subtitles_lib::asr::whisper_model::{
    cancel_download, model_path, model_ready, start_download, DownloadHandle, DownloadState,
};
use live_subtitles_lib::audio::{create_source, SourceKind};
use live_subtitles_lib::events::{AudioLevelPayload, ErrorPayload, HeartbeatPayload};
use live_subtitles_lib::pipeline::backpressure::TranslateSink;
use live_subtitles_lib::pipeline::{EventSink, Pipeline};

/// 翻译侧空 sink（ASR-only 管道占位；与 swap_smoke 模式一致）
struct NoopTranslate;
impl TranslateSink for NoopTranslate {
    fn subtitle_updated(&self, _p: live_subtitles_lib::events::SubtitleUpdatedPayload) {}
    fn error(&self, _p: ErrorPayload) {}
    fn dropped(&self, _id: &str, _reason: &str) {}
}

/// 真实 app data 目录（与 .app 内 whisper_models_dir(app) 同一落位）
fn real_app_data() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME");
    PathBuf::from(home)
        .join("Library/Application Support/com.frank.live-subtitles")
}

/// 等下载进入终态（Done/Failed/回 Idle=取消）；返回最终 state
fn wait_terminal(handle: &Arc<DownloadHandle>, secs: u64) -> DownloadState {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let st = handle.state.lock().unwrap().clone();
        match st {
            DownloadState::Running => {}
            other => return other,
        }
        if Instant::now() > deadline {
            return DownloadState::Running; // 超时仍 Running（上层按 Failed 处理）
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// 进度观察器：记录 (时刻, downloaded) 序列（单调性断言数据源）
struct ProgressTrace {
    samples: Mutex<Vec<(Instant, u64)>>,
}

fn collect_progress(handle: &Arc<DownloadHandle>) -> Arc<ProgressTrace> {
    let trace = Arc::new(ProgressTrace {
        samples: Mutex::new(vec![]),
    });
    let t2 = Arc::clone(&trace);
    *handle.on_progress.lock().unwrap() = Some(Box::new(move |p| {
        t2.samples.lock().unwrap().push((Instant::now(), p.downloaded));
    }));
    Arc::clone(&trace)
}

fn monotonic(trace: &ProgressTrace) -> bool {
    let s = trace.samples.lock().unwrap();
    s.windows(2).all(|w| w[0].1 <= w[1].1)
}

// ============================================================================
// G-1/G-2/G-3：真实下载 + 断点续传
// ============================================================================

#[test]
#[ignore = "真实网络下载 147MB + 真实取消重连，仅本机手动跑"]
fn download_cancel_resume_finish_real_network() {
    let app_data = real_app_data();
    println!("== G-1/G-2/G-3 真实下载链路（app_data={}）==", app_data.display());

    // 若模型已就绪：只补断点续传观测无意义，直接跑 G-5 前置校验路径
    if model_ready(&app_data) {
        println!("模型已就绪（此前已下载完成）——下载断言走幂等路径");
    }

    // ---- 阶段 1：启动下载，等 .part 有实质内容后取消 ----
    let handle = Arc::new(DownloadHandle::default());
    let trace = collect_progress(&handle);
    let started = start_download(&app_data, &handle).expect("start_download");
    assert!(started, "首次启动应返回 true");

    // 等下载推进到 ≥8MB 再取消（太小可能没建好 .part；太大浪费时间）
    let cancel_at = {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let dl = handle.progress.lock().unwrap().downloaded;
            if dl >= 8_000_000 {
                break dl;
            }
            if Instant::now() > deadline {
                panic!("60s 内下载未达 8MB（网络异常？downloaded={}）", dl);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    cancel_download(&handle);
    let st = wait_terminal(&handle, 30);
    println!(
        "cancel 于 {}MB，终态 {:?}，.part 采样 {} 条",
        cancel_at / 1_000_000,
        st,
        trace.samples.lock().unwrap().len()
    );
    // 取消语义：状态回 Idle（.part 保留）；Failed 也接受（cancel 与 curl 退出竞争），
    // 但断点续传的前提（.part 存在且非空）必须成立
    assert!(st != DownloadState::Running, "取消后不应仍在 Running");
    let part = app_data.join("models/ggml-base.bin.part");
    let part_size_after_cancel = part.metadata().map(|m| m.len()).unwrap_or(0);
    println!("cancel 后 .part = {} 字节", part_size_after_cancel);
    assert!(
        part_size_after_cancel > 1_000_000,
        "G-3 前提：取消后 .part 应保留 >1MB，实际 {part_size_after_cancel}"
    );
    assert!(monotonic(&trace), "进度 downloaded 必须单调不减");

    // ---- 阶段 2：断点续传——重启下载，起点必须 ≈ .part 大小（非 0） ----
    let handle2 = Arc::new(DownloadHandle::default());
    let trace2 = collect_progress(&handle2);
    let resumed = start_download(&app_data, &handle2).expect("restart download");
    assert!(resumed, "重启下载应返回 true");
    // start_download 把 downloaded 初始化为 part_size（断点起点）——直接读首值
    let resume_origin = handle2.progress.lock().unwrap().downloaded;
    println!(
        "断点续传起点 = {}MB（.part={}MB）",
        resume_origin / 1_000_000,
        part_size_after_cancel / 1_000_000
    );
    assert!(
        resume_origin >= part_size_after_cancel.saturating_sub(2_000_000).max(1),
        "G-3 核心：续传起点应接近 .part 大小（{resume_origin} vs {part_size_after_cancel}），而非从 0 重来"
    );

    // ---- 阶段 3：等下载完成（147MB 视网速 1–10min）----
    let st2 = wait_terminal(&handle2, 600);
    println!("下载终态: {:?}（trace2 采样 {} 条）", st2, trace2.samples.lock().unwrap().len());
    assert_eq!(st2, DownloadState::Done, "下载应完成（网络/校验失败会 Failed）");
    assert!(monotonic(&trace2), "续传阶段进度同样单调");
    assert!(
        model_ready(&app_data),
        "完成后 model_ready 应为 true（尺寸精确 + SHA256 已在 finish_and_verify 内校验）"
    );
    assert!(!app_data.join("models/ggml-base.bin.part").exists(), ".part 应已改名移走");
    println!("G-1/G-2/G-3 PASS：模型就位于 {}", model_path(&app_data).display());
}

// ============================================================================
// G-5：运行中切 whisper 档时效（tap 不断流 + 加载+首事件 ≤10s）
// ============================================================================

struct G5Sink {
    levels: AtomicU64,
    beats: AtomicU64,
    errors: AtomicU64,
    /// 首个 audio-level 到达时刻（管道 start 返回后计时）
    first_level: Mutex<Option<Instant>>,
}

impl EventSink for G5Sink {
    fn audio_level(&self, _p: AudioLevelPayload) {
        self.levels.fetch_add(1, Ordering::Relaxed);
        let mut f = self.first_level.lock().unwrap();
        if f.is_none() {
            *f = Some(Instant::now());
        }
    }
    fn heartbeat(&self, _p: HeartbeatPayload) {
        self.beats.fetch_add(1, Ordering::Relaxed);
    }
    fn subtitle_partial(&self, _p: live_subtitles_lib::events::SubtitlePartialPayload) {}
    fn subtitle_line(&self, _p: live_subtitles_lib::events::SubtitleLinePayload) {}
    fn error(&self, _p: ErrorPayload) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }
}

/// 静音循环（与 swap_smoke 同款；tap 供帧 + 扬声器零外放）
fn spawn_silent_loop(secs: u64) {
    const RATE: u32 = 44_100;
    const SECS: u32 = 60;
    let data_len = RATE * SECS * 2;
    let mut buf: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&RATE.to_le_bytes());
    buf.extend_from_slice(&(RATE * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    buf.resize(44 + data_len as usize, 0);
    let path = std::env::temp_dir().join("live-subtitles-dl-silent.wav");
    if std::fs::write(&path, &buf).is_err() {
        println!("WARN: 静音 wav 生成失败——音频断言将可能失败");
        return;
    }
    let loops = secs / 60 + 2;
    let script = format!(
        "for i in $(seq 1 {loops}); do afplay '{}' >/dev/null 2>&1; done &",
        path.display()
    );
    let _ = std::process::Command::new("bash").arg("-c").arg(script).spawn();
}

#[test]
#[ignore = "需要模型已就绪 + 真实 tap，仅本机手动跑（先跑上面的下载测试）"]
fn whisper_mode_switch_latency_real_tap() {
    let app_data = real_app_data();
    assert!(
        model_ready(&app_data),
        "模型未就绪——先跑 download_cancel_resume_finish_real_network"
    );
    let model = model_path(&app_data);
    println!("== G-5 whisper 档切换时效（model={}）==", model.display());

    // whisper 引擎冷加载单独量化（G-5 的主要成本项）
    let t_load = Instant::now();
    let engine = live_subtitles_lib::asr::whisper::WhisperEngine::load(
        &model.to_string_lossy(),
        "en",
    )
    .expect("whisper load");
    let load_secs = t_load.elapsed().as_secs_f64();
    drop(engine);
    println!("WhisperEngine::load 冷加载 = {load_secs:.2}s");

    // 管道级：tap + whisper 档（asr 复合编码与 commands.rs start_pipeline_locked 同构）
    spawn_silent_loop(90);
    let sink = Arc::new(G5Sink {
        levels: AtomicU64::new(0),
        beats: AtomicU64::new(0),
        errors: AtomicU64::new(0),
        first_level: Mutex::new(None),
    });
    let sink2 = Arc::clone(&sink);
    struct S(Arc<G5Sink>);
    impl EventSink for S {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p);
        }
        fn heartbeat(&self, p: HeartbeatPayload) {
            self.0.heartbeat(p);
        }
        fn subtitle_partial(&self, p: live_subtitles_lib::events::SubtitlePartialPayload) {
            self.0.subtitle_partial(p);
        }
        fn subtitle_line(&self, p: live_subtitles_lib::events::SubtitleLinePayload) {
            self.0.subtitle_line(p);
        }
        fn error(&self, p: ErrorPayload) {
            self.0.error(p);
        }
    }

    let t_switch = Instant::now();
    let mut source = create_source(SourceKind::System);
    let asr_code = format!("{}::en", model.to_string_lossy());
    let mut pipeline = Pipeline::start(
        source.as_mut(),
        Box::new(S(sink2)),
        Some((asr_code, live_subtitles_lib::asr::AsrMode::Whisper)),
        None, // ASR-only（G-5 焦点是档位切换时效，翻译链路 D-3 已自动化）
        Arc::new(NoopTranslate),
        Box::new(|_e, _s| Err(live_subtitles_lib::translate::TranslateError::Cancelled)),
    )
    .expect("pipeline start (whisper)");

    // 首个 audio-level 到达 = 切换生效面（tap 供帧 + whisper 线程已在跑）
    {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if sink.first_level.lock().unwrap().is_some() || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let first_level_lag = sink
        .first_level
        .lock()
        .unwrap()
        .map(|t| t.duration_since(t_switch).as_secs_f64())
        .unwrap_or(f64::MAX);
    println!("切换→首个 audio-level = {first_level_lag:.2}s（预算 10s）");
    assert!(first_level_lag <= 10.0, "G-5：切换生效 >10s（{first_level_lag:.2}s）");

    // 稳定窗口：音频持续（tap 不断流）
    std::thread::sleep(Duration::from_secs(15));
    let levels = sink.levels.load(Ordering::Relaxed);
    let beats = sink.beats.load(Ordering::Relaxed);
    let errors = sink.errors.load(Ordering::Relaxed);
    println!("稳定 15s：levels={levels} beats={beats} errors={errors}");
    assert!(levels >= 15, "tap 应持续供帧（levels={levels}）");
    assert_eq!(errors, 0, "切换期不应有 error 事件");

    // 完整切换周期：stop → 重建（模拟 set_asr_mode 的 stop→start 路径，热缓存）
    let t_cycle = Instant::now();
    pipeline.stop();
    let mut source2 = create_source(SourceKind::System);
    let sink_b = Arc::new(G5Sink {
        levels: AtomicU64::new(0),
        beats: AtomicU64::new(0),
        errors: AtomicU64::new(0),
        first_level: Mutex::new(None),
    });
    let sink_b2 = Arc::clone(&sink_b);
    struct S2(Arc<G5Sink>);
    impl EventSink for S2 {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p);
        }
        fn heartbeat(&self, p: HeartbeatPayload) {
            self.0.heartbeat(p);
        }
        fn subtitle_partial(&self, p: live_subtitles_lib::events::SubtitlePartialPayload) {
            self.0.subtitle_partial(p);
        }
        fn subtitle_line(&self, p: live_subtitles_lib::events::SubtitleLinePayload) {
            self.0.subtitle_line(p);
        }
        fn error(&self, p: ErrorPayload) {
            self.0.error(p);
        }
    }
    let asr_code2 = format!("{}::en", model.to_string_lossy());
    let mut pipeline2 = Pipeline::start(
        source2.as_mut(),
        Box::new(S2(sink_b2)),
        Some((asr_code2, live_subtitles_lib::asr::AsrMode::Whisper)),
        None,
        Arc::new(NoopTranslate),
        Box::new(|_e, _s| Err(live_subtitles_lib::translate::TranslateError::Cancelled)),
    )
    .expect("pipeline restart (whisper)");
    {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if sink_b.first_level.lock().unwrap().is_some() || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let cycle_secs = t_cycle.elapsed().as_secs_f64();
    let cycle_first_level = sink_b
        .first_level
        .lock()
        .unwrap()
        .map(|_| ())
        .map(|_| t_cycle.elapsed().as_secs_f64())
        .unwrap_or(f64::MAX);
    println!("stop→重建→首事件 完整周期 = {cycle_secs:.2}s（首事件 {cycle_first_level:.2}s，预算 10s）");
    assert!(cycle_secs <= 10.0, "G-5：完整切换周期 >10s（{cycle_secs:.2}s）");

    pipeline2.stop();
    println!(
        "G-5 PASS：冷加载 {load_secs:.2}s / 切换生效 {first_level_lag:.2}s / 完整周期 {cycle_secs:.2}s"
    );
}
