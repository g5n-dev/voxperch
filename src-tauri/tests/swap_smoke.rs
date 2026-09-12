//! D-3 翻译引擎热切换真机冒烟（真实 tap + 真实 embedded GGUF 引擎；仅本机手动跑）：
//!
//! `cargo test --test swap_smoke -- --ignored --nocapture`
//!
//! 自动化人工清单 D-3（manual-verification-checklist.md）：
//! 「运行中切翻译引擎 embedded ↔ off：字幕流不断流、切换 ≤10s；
//!   切 off 后活动监视器 RSS 掉 ~1.2GB（模型卸载）」
//!
//! 此前 swap 只有 echo 假引擎的管道级测试（pipeline::tests::swap_translate_keeps_pipeline_alive），
//! 真实 GGUF 权重的加载/卸载时效与 RSS 回落从未量化——本测试补齐：
//!
//! 验收面（对齐 checklist D-3 与架构 T03「懒加载 ≤10s」）：
//! 1. swap off 时效：feeder disable + 旧 dispatcher stop（含引擎线程 join、
//!    ~1.2GB 权重 drop）总耗时 ≤10s
//! 2. swap on（embedded 回来）时效：新 dispatcher 起 + 真实模型冷加载 + 首句回填 ≤10s
//!    （复用 T03 懒加载预算；实测历史热缓存 0.31–0.73s，冷 10.5s 已记偏差 #3）
//! 3. RSS 卸载回落：切 off 稳定后 RSS 相比双语峰值回落 ≥500MB（权重 ~1.2GB 归零 +
//!    分配器保持余量；ps rss 采样，宽松下界防抖）
//! 4. 音频流连续性：swap 全程 tap 不断流（audio_seconds ≥90% 覆盖）
//!
//! 注：RSS 采样口径与 stress_smoke 相同（ps -o rss= -p $PPID，父进程=本测试进程）；
//! Metal 缓冲在权重释放后由 malloc zone 归还，允许秒级滞后——回落判定轮询等 20s。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use live_subtitles_lib::audio::{create_source, SourceKind};
use live_subtitles_lib::events::{
    AudioLevelPayload, ErrorPayload, HeartbeatPayload, SubtitleLinePayload, SubtitlePartialPayload,
};
use live_subtitles_lib::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use live_subtitles_lib::pipeline::{EventSink, Pipeline, TranslateConfig};
use live_subtitles_lib::translate::embedded::{resolve_model_path, EmbeddedTranslator};
use live_subtitles_lib::translate::EngineKind;

struct SwapSink {
    levels: std::sync::atomic::AtomicU64,
    beats: std::sync::atomic::AtomicU64,
    errors: std::sync::atomic::AtomicU64,
}

impl EventSink for SwapSink {
    fn audio_level(&self, _p: AudioLevelPayload) {
        self.levels.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn heartbeat(&self, _p: HeartbeatPayload) {
        self.beats.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn subtitle_partial(&self, _p: SubtitlePartialPayload) {}
    fn subtitle_line(&self, _p: SubtitleLinePayload) {}
    fn error(&self, _p: ErrorPayload) {
        self.errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

struct CollectUpdated {
    updated: Mutex<Vec<String>>,
}

impl TranslateSink for CollectUpdated {
    fn subtitle_updated(&self, p: live_subtitles_lib::events::SubtitleUpdatedPayload) {
        self.updated.lock().unwrap().push(p.id.clone());
    }
    fn error(&self, _p: ErrorPayload) {}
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

/// 静音循环播放（与 stress_smoke 同款）：tap 持续供帧、扬声器零外放。
/// swap 验证需要音频流持续在跑（断流断言的前提），无人值守安全。
fn spawn_silent_loop(secs: u64) {
    const RATE: u32 = 44_100;
    const SECS: u32 = 60;
    let data_len = RATE * SECS * 2; // 16bit mono
    let mut buf: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&RATE.to_le_bytes());
    buf.extend_from_slice(&(RATE * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    buf.resize(44 + data_len as usize, 0);
    let path = std::env::temp_dir().join("live-subtitles-swap-silent.wav");
    if std::fs::write(&path, &buf).is_err() {
        println!("WARN: 静音 wav 生成失败——音频连续性断言将可能失败");
        return;
    }
    let loops = secs / 60 + 2;
    // afplay stdout 重定向防管道写端持有（stress_smoke Run #13 坑）
    let script = format!(
        "for i in $(seq 1 {loops}); do afplay '{}' >/dev/null 2>&1; done &",
        path.display()
    );
    let _ = std::process::Command::new("bash").arg("-c").arg(script).spawn();
}

/// 轮询等 RSS 回落到位（Metal/malloc zone 归还有秒级滞后）
fn wait_rss_below(threshold: f64, secs: u64) -> f64 {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut now = rss_mb();
    while now > threshold && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        now = rss_mb();
    }
    now
}

#[test]
#[ignore] // 需要真实音频输出 + GGUF 模型，仅本机手动跑
fn swap_embedded_off_on_real_engine() {
    let total_start = Instant::now();
    println!("== D-3 热切换冒烟（真实 embedded 引擎）==");
    println!("start rss: {:.0} MB", rss_mb());

    let sink = Arc::new(SwapSink {
        levels: std::sync::atomic::AtomicU64::new(0),
        beats: std::sync::atomic::AtomicU64::new(0),
        errors: std::sync::atomic::AtomicU64::new(0),
    });
    let sink2 = Arc::clone(&sink);
    struct S(Arc<SwapSink>);
    impl EventSink for S {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p);
        }
        fn heartbeat(&self, p: HeartbeatPayload) {
            self.0.heartbeat(p);
        }
        fn subtitle_partial(&self, p: SubtitlePartialPayload) {
            self.0.subtitle_partial(p);
        }
        fn subtitle_line(&self, p: SubtitleLinePayload) {
            self.0.subtitle_line(p);
        }
        fn error(&self, p: ErrorPayload) {
            self.0.error(p);
        }
    }

    let translate_concrete = Arc::new(CollectUpdated {
        updated: Mutex::new(vec![]),
    });
    let translate_sink: Arc<dyn TranslateSink> = translate_concrete.clone();

    let model_path = resolve_model_path(None);
    println!("model: {}", model_path.display());
    if !model_path.exists() {
        panic!("gguf missing: {}（先下载模型到 src-tauri/models/）", model_path.display());
    }

    // EngineFactory 是 FnOnce Box（swap 一次消耗一个）——工厂函数按需新建
    let make_factory = |mp: std::path::PathBuf| -> live_subtitles_lib::pipeline::backpressure::EngineFactory {
        Box::new(move |_kind, sink| {
            let mp2 = mp.clone();
            Ok(TranslateDispatcher::start(EngineKind::Embedded, sink, move || {
                EmbeddedTranslator::load(&mp2)
            }))
        })
    };

    // 管道：tap + 无 ASR（ASR 需 .app+TCC；D-3 验收焦点是翻译链路与音频连续性）+ embedded
    let mut source = create_source(SourceKind::System);
    let mut pipeline = Pipeline::start(
        source.as_mut(),
        Box::new(S(sink2)),
        None,
        Some(TranslateConfig {
            engine: EngineKind::Embedded,
            source_lang: "en".into(),
            target_lang: "zh".into(),
        }),
        translate_sink.clone(),
        make_factory(model_path.clone()),
    )
    .expect("pipeline start");

    // 音频供给（整窗静音循环）
    spawn_silent_loop(180);

    // 阶段 1：加载模型并稳定运行（预热 2 句触发懒加载 + KV 会话建立）
    let count = || translate_concrete.updated.lock().unwrap().len();
    let t_load = Instant::now();
    {
        let feeder = pipeline.feeder.lock().unwrap();
        feeder.send("warm-1", "Hello everyone, this is a warmup sentence.");
        feeder.send("warm-2", "The system is preparing for the engine switch test.");
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    while count() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(count(), 2, "预热 2 句应全部回填（模型懒加载 + 翻译链路通）");
    println!("model load + warmup: {:.2}s, rss: {:.0} MB", t_load.elapsed().as_secs_f64(), rss_mb());

    // 稳定 5s 采样双语峰值 RSS（多次取 max 防 dip）
    std::thread::sleep(Duration::from_secs(5));
    let mut rss_peak = rss_mb();
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(1));
        rss_peak = rss_peak.max(rss_mb());
    }
    println!("bilingual rss peak: {:.0} MB", rss_peak);

    let levels_before = sink.levels.load(std::sync::atomic::Ordering::Relaxed);

    // 阶段 2：swap → off（模型卸载）。验收点①：≤10s；验收点③：RSS 回落 ≥500MB
    let t_off = Instant::now();
    pipeline
        .swap_translate(
            TranslateConfig {
                engine: EngineKind::Off,
                source_lang: "en".into(),
                target_lang: "zh".into(),
            },
            translate_sink.clone(),
            make_factory(model_path.clone()),
        )
        .expect("swap off");
    let off_secs = t_off.elapsed().as_secs_f64();
    println!("swap→off took: {off_secs:.2}s");
    assert!(off_secs <= 10.0, "swap off 应 ≤10s，实测 {off_secs:.2}s");

    // RSS 回落（轮询 20s：Metal 缓冲 + malloc zone 归还有滞后）
    let rss_after_off = wait_rss_below(rss_peak - 500.0, 20);
    println!("rss after off: {:.0} MB (peak {:.0} MB, drop {:.0} MB)", rss_after_off, rss_peak, rss_peak - rss_after_off);
    assert!(
        rss_peak - rss_after_off >= 500.0,
        "切 off 后 RSS 应回落 ≥500MB（权重卸载），peak {rss_peak:.0} → {rss_after_off:.0} MB"
    );

    // off 态行为验证：feeder 短路，送句无回填无 panic（3s 观察窗）
    let count_at_off = count();
    {
        let feeder = pipeline.feeder.lock().unwrap();
        feeder.send("off-1", "This sentence goes nowhere while translation is off.");
    }
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(count(), count_at_off, "off 态送句不应回填（feeder 短路）");

    let levels_mid = sink.levels.load(std::sync::atomic::Ordering::Relaxed);

    // 阶段 3：swap → embedded 回来（模型重新加载）。验收点②：≤10s 含首句回填
    let t_on = Instant::now();
    pipeline
        .swap_translate(
            TranslateConfig {
                engine: EngineKind::Embedded,
                source_lang: "en".into(),
                target_lang: "zh".into(),
            },
            translate_sink.clone(),
            make_factory(model_path.clone()),
        )
        .expect("swap on");
    // swap 调用本身即时返回（懒加载）——完整时效 = swap + 首句触发加载 + 回填
    {
        let feeder = pipeline.feeder.lock().unwrap();
        feeder.send("back-1", "The engine is back online for the final check.");
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while count() < count_at_off + 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let on_secs = t_on.elapsed().as_secs_f64();
    let backed = count();
    assert!(
        backed > count_at_off,
        "swap on 后首句应回填（{backed} vs {count_at_off}+1）"
    );
    println!("swap→on + first backfill: {on_secs:.2}s (cold reload + translate), rss: {:.0} MB", rss_mb());
    assert!(on_secs <= 10.0, "swap on（含模型重载+首句回填）应 ≤10s，实测 {on_secs:.2}s");

    // 验收点④：音频流连续性——swap 全程 levels 持续增长 + audio_seconds 覆盖
    std::thread::sleep(Duration::from_secs(3));
    let levels_after = sink.levels.load(std::sync::atomic::Ordering::Relaxed);
    let h = pipeline.health();
    let elapsed = total_start.elapsed().as_secs_f64();
    assert!(
        levels_after > levels_mid && levels_mid > levels_before,
        "swap 前中后电平事件应持续增长（音频不断流）：before {} / mid {} / after {}",
        levels_before,
        levels_mid,
        levels_after
    );
    assert!(
        h.audio_seconds >= elapsed * 0.9,
        "音频累计 {:.1}s 应 ≥ 总时长 {elapsed:.1}s 的 90%（tap 断流）",
        h.audio_seconds
    );

    let errors = sink.errors.load(std::sync::atomic::Ordering::Relaxed);
    println!(
        "\n== D-3 结果 ==\nswap off: {off_secs:.2}s | swap on+backfill: {on_secs:.2}s | \
         rss: {rss_peak:.0}→{rss_after_off:.0} MB (-{:.0}) | audio: {:.1}s/{elapsed:.1}s | \
         levels: {}→{}→{} | errors: {errors}",
        rss_peak - rss_after_off,
        h.audio_seconds,
        levels_before,
        levels_mid,
        levels_after
    );
    assert_eq!(errors, 0, "全程不应有 error 事件");
    println!("✅ SWAP SMOKE PASS: 切换时效 / RSS 卸载回落 / off 短路 / 音频连续 / 零错误");

    pipeline.stop();
    // llama.cpp 0.1.156 退出期 Metal 析构 abort 规避（stress_smoke 同款）
    unsafe { libc::_exit(0) };
}
