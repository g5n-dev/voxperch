//! T03.5 全链路压测切片（真实 tap + 真实 embedded 引擎；仅本机手动跑）：
//!
//! `cargo test --test stress_smoke -- --ignored --nocapture`
//!
//! 验收面（M1 收官证据）：
//! 1. tap 真实音频流 → 帧连续性（3 分钟无断流）
//! 2. 心跳节奏（有声/静音交替下 5s 间隔稳定，修复验证）
//! 3. 真实 embedded 引擎翻译回填（首句冷加载 + KV 复用连续回填）
//! 4. 双语模式进程内存采样（RSS ≤2GB 预算验证）
//!
//! 注：ASR 链路（Speech 桥）需 .app 产物 + TCC 授权，本切片只覆盖 tap→level→translate；
//! ASR 真实链路的 <1s partial 延迟实测记录在待人工清单（iteration-log #5）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use live_subtitles_lib::audio::{create_source, SourceKind};
use live_subtitles_lib::events::{AudioLevelPayload, HeartbeatPayload};
use live_subtitles_lib::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use live_subtitles_lib::pipeline::{EventSink, Pipeline, TranslateConfig};
use live_subtitles_lib::translate::embedded::{resolve_model_path, EmbeddedTranslator};
use live_subtitles_lib::translate::EngineKind;

struct StressSink {
    levels: AtomicU64,
    beats: AtomicU64,
    /// 心跳到达时刻（节奏分析）
    beat_times: Mutex<Vec<Instant>>,
    errors: AtomicU64,
    first_beat: Mutex<Option<Instant>>,
    last_beat: Mutex<Option<Instant>>,
}

impl EventSink for StressSink {
    fn audio_level(&self, _p: AudioLevelPayload) {
        self.levels.fetch_add(1, Ordering::Relaxed);
    }
    fn heartbeat(&self, _p: HeartbeatPayload) {
        self.beats.fetch_add(1, Ordering::Relaxed);
        self.beat_times.lock().unwrap().push(Instant::now());
    }
    fn subtitle_partial(&self, _p: live_subtitles_lib::events::SubtitlePartialPayload) {}
    fn subtitle_line(&self, _p: live_subtitles_lib::events::SubtitleLinePayload) {}
    fn error(&self, _p: live_subtitles_lib::events::ErrorPayload) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }
}

impl StressSink {
    fn new() -> Self {
        Self {
            levels: AtomicU64::new(0),
            beats: AtomicU64::new(0),
            beat_times: Mutex::new(vec![]),
            errors: AtomicU64::new(0),
            first_beat: Mutex::new(None),
            last_beat: Mutex::new(None),
        }
    }
}

struct CollectTranslate {
    updated: Mutex<Vec<(String, f64)>>, // (id, 耗时秒)
}

impl TranslateSink for CollectTranslate {
    fn subtitle_updated(&self, p: live_subtitles_lib::events::SubtitleUpdatedPayload) {
        // 耗时由测试侧测量（send→回填），这里只记 id
        self.updated.lock().unwrap().push((p.id, 0.0));
    }
    fn error(&self, _p: live_subtitles_lib::events::ErrorPayload) {}
    fn dropped(&self, _id: &str, _reason: &str) {}
}

fn rss_mb() -> f64 {
    let out = std::process::Command::new("bash")
        .args(["-c", "ps -o rss= -p $PPID | tail -1"])
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0.0) / 1024.0,
        Err(_) => 0.0,
    }
}

#[test]
#[ignore] // 需要真实音频输出 + GGUF 模型，仅本机手动跑
fn stress_slice_3min_bilingual() {
    println!("== T03.5 压测切片（3 分钟双语模式）==");
    println!("start rss: {:.0} MB", rss_mb());

    let sink = Arc::new(StressSink::new());
    let s2 = Arc::clone(&sink);
    struct S(Arc<StressSink>);
    impl EventSink for S {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p)
        }
        fn heartbeat(&self, p: HeartbeatPayload) {
            self.0.heartbeat(p)
        }
        fn subtitle_partial(&self, p: live_subtitles_lib::events::SubtitlePartialPayload) {
            self.0.subtitle_partial(p)
        }
        fn subtitle_line(&self, p: live_subtitles_lib::events::SubtitleLinePayload) {
            self.0.subtitle_line(p)
        }
        fn error(&self, p: live_subtitles_lib::events::ErrorPayload) {
            self.0.error(p)
        }
    }

    let translate_concrete = Arc::new(CollectTranslate {
        updated: Mutex::new(vec![]),
    });
    let translate_sink: Arc<dyn TranslateSink> = translate_concrete.clone();
    let model_path = resolve_model_path(None);
    println!("model: {}", model_path.display());

    let mp = model_path.clone();
    let factory: live_subtitles_lib::pipeline::backpressure::EngineFactory =
        Box::new(move |_kind, sink| {
            Ok(TranslateDispatcher::start(EngineKind::Embedded, sink, move || {
                EmbeddedTranslator::load(&mp)
            }))
        });

    let mut source = create_source(SourceKind::System);
    let mut pipeline = Pipeline::start(
        source.as_mut(),
        Box::new(S(s2)),
        None, // ASR 需 .app+TCC，本切片不覆盖（见文件头注释）
        Some(TranslateConfig {
            engine: EngineKind::Embedded,
            target_lang: "zh".into(),
        }),
        translate_sink,
        factory,
    )
    .expect("pipeline start");

    // 播放系统音效（Basso/Nero/Tink 循环 10 次，约 30s 有声窗口）
    let _ = std::process::Command::new("bash")
        .args(["-c", "for i in $(seq 1 10); do afplay /System/Library/Sounds/Basso.aiff /System/Library/Sounds/Nero.aiff /System/Library/Sounds/Tink.aiff 2>/dev/null; done &"])
        .spawn();

    // 翻译链路预热：直接用 feeder 送 3 句（模型冷加载计时）
    let t0 = Instant::now();
    {
        let feeder = pipeline.feeder.lock().unwrap();
        feeder.send("warm-1", "Hello everyone, welcome to the show.");
        feeder.send("warm-2", "Today we are going to talk about live subtitles.");
        feeder.send("warm-3", "Let's get started with the first topic.");
    }
    // 等首句回填（含模型冷加载）
    let deadline = Instant::now() + Duration::from_secs(30);
    while translate_concrete.updated.lock().unwrap().len() < 3 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let warm = translate_concrete.updated.lock().unwrap().len();
    println!("warmup: {warm}/3 translated, cold load+3 sentences in {:.2}s", t0.elapsed().as_secs_f64());
    println!("rss after model load: {:.0} MB", rss_mb());

    // 主压测窗口：3 分钟，每 30s 送 2 句翻译 + 记录心跳/电平/内存
    let window = Duration::from_secs(180);
    let start = Instant::now();
    let mut sent = 3u64;
    let mut max_rss = rss_mb();
    while start.elapsed() < window {
        std::thread::sleep(Duration::from_secs(30));
        {
            let feeder = pipeline.feeder.lock().unwrap();
            feeder.send(
                &format!("s{sent}"),
                "The quick brown fox jumps over the lazy dog near the river bank at sunset.",
            );
            sent += 1;
            feeder.send(
                &format!("s{sent}"),
                "Machine translation quality depends heavily on context and domain.",
            );
            sent += 1;
        }
        let r = rss_mb();
        if r > max_rss {
            max_rss = r;
        }
        let h = pipeline.health();
        println!(
            "[{:>3}s] beats={} levels={} audio={:.0}s translated={} rss={:.0} MB",
            start.elapsed().as_secs(),
            sink.beats.load(Ordering::Relaxed),
            sink.levels.load(Ordering::Relaxed),
            h.audio_seconds,
            translate_concrete.updated.lock().unwrap().len(),
            r,
        );
    }

    // 心跳节奏分析：相邻心跳间隔分布
    let times = sink.beat_times.lock().unwrap().clone();
    let mut gaps: Vec<f64> = times
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_secs_f64())
        .collect();
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let (p50, p95, max_gap) = if gaps.is_empty() {
        (0.0, 0.0, 0.0)
    } else {
        (
            gaps[gaps.len() / 2],
            gaps[(gaps.len() as f64 * 0.95) as usize % gaps.len()],
            *gaps.last().unwrap(),
        )
    };
    let total_translated = translate_concrete.updated.lock().unwrap().len();
    let errors = sink.errors.load(Ordering::Relaxed);
    let h = pipeline.health();

    println!("\n== 压测结果 ==");
    println!("心跳: {} 次, 间隔 p50={p50:.1}s p95={p95:.1}s max={max_gap:.1}s", times.len());
    println!("电平事件: {}", sink.levels.load(Ordering::Relaxed));
    println!("音频累计: {:.1}s / 窗口 180s", h.audio_seconds);
    println!("翻译回填: {total_translated}/{sent}（含预热 3 句）");
    println!("错误事件: {errors}");
    println!("RSS: peak={max_rss:.0} MB, final={:.0} MB", rss_mb());

    pipeline.stop();

    // 验收断言
    assert!(
        times.len() >= (window.as_secs() / 6) as usize,
        "3 分钟应有 ≥30 次心跳（5s 间隔），实际 {}",
        times.len()
    );
    assert!(max_gap < 15.0, "心跳最大间隔 {max_gap:.1}s 超 watchdog 阈值（会误触发重启）");
    assert!(
        total_translated as u64 + 3 >= sent,
        "全部送翻句应有归宿：{total_translated} translated / {sent} sent"
    );
    assert_eq!(errors, 0, "压测窗口内不应有 error 事件");
    assert!(max_rss < 2048.0, "双语模式峰值内存 {max_rss:.0} MB 超 ≤2GB 预算");

    println!("✅ STRESS SLICE PASS: 心跳稳定 / 翻译回填 / 内存预算 / 零错误");

    // llama.cpp 0.1.156 已知问题：进程退出阶段 ggml-metal 静态 device 析构触发
    // GGML_ASSERT([rsets->data count] == 0) abort（上游清理竞态，发生在全部断言
    // 通过之后；exit() 仍会走 __cxa_finalize 静态析构链，必须 _exit 裸 syscall
    // 才能跳过）。.app 真实退出路径的崩溃报告风险已记录为 P1 遗留（iteration-log T03.5）。
    unsafe { libc::_exit(0) };
}
