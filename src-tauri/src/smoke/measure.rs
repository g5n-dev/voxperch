//! P0 自测量 harness（Run #15）：M1 核心指标首次 .app 内自动化。
//!
//! 触发方式：`open --env VP_SMOKE_MEASURE=1 --stdout <log> --stderr <log> <app>`
//! （lib.rs run() 入口最先分流进来；scripts/p0-measure.sh 一键封装）
//!
//! 覆盖人工清单 P0 路径（manual-verification-checklist.md）：
//! - C-1：Speech TCC 授权状态检查（Authorized 才继续；否则报告等待项）
//! - C-2：<1s partial 首字（zh-CN 真机，say Tingting 合成语音外放 → tap → 系统 ASR）
//! - D-1：译文回填延迟与方向正确性（zh→en，embedded qwen2.5:1.5b）
//!
//! 验收口径（对齐 checklist C-2/D-1 与架构 2.4 预算）：
//! - partial 首字 ≤1s（onset 锚点 = 首个非静音电平事件，20Hz 粒度）
//! - final 定稿 ≤3s（句尾静音后语义完整）
//! - 译文回填：预热后 ≤1s（架构 T03 验收 0.3–0.7s/句的量化证据）
//!
//! 退出：报告写 artifacts JSON 后 `_exit(0)`（llama.cpp Metal 析构 abort 规避，
//! stress_smoke 同款）。
//!
//! 模块归属：必须在 lib 内（要进 .app 产物）；单测就放本模块（judge/方向校验纯函数）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::{create_source, SourceKind};
use crate::events::{
    AudioLevelPayload, ErrorPayload, HeartbeatPayload, SubtitleLinePayload, SubtitlePartialPayload,
    SubtitleUpdatedPayload,
};
use crate::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use crate::pipeline::{EventSink, Pipeline, TranslateConfig};
use crate::translate::embedded::{resolve_model_path, EmbeddedTranslator};
use crate::translate::EngineKind;

// 电平静音阈值与 level.rs SILENCE_RMS_THRESHOLD 同口径（私有常量，本地等值）
const SILENCE_RMS: f32 = 1e-3;

/// 是否被要求进入自测量模式（lib.rs run() 入口调用）
pub fn should_run() -> bool {
    std::env::var("VP_SMOKE_MEASURE")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

// ===== 采集 sink：全部事件入队，测量线程统一配对 =====

struct MeasureSink {
    /// 电平事件时刻序列（onset 锚点：首个超阈事件）
    level_above_silence: Mutex<Vec<Instant>>,
    levels: AtomicU64,
    /// partial 事件（时刻, 文本）——首字延迟测量主体
    partials: Mutex<Vec<(Instant, String)>>,
    /// final 事件（时刻, ULID, 文本）
    finals: Mutex<Vec<(Instant, String, String)>>,
    errors: Mutex<Vec<ErrorPayload>>,
    heartbeats: AtomicU64,
}

impl MeasureSink {
    fn new() -> Self {
        Self {
            level_above_silence: Mutex::new(vec![]),
            levels: AtomicU64::new(0),
            partials: Mutex::new(vec![]),
            finals: Mutex::new(vec![]),
            errors: Mutex::new(vec![]),
            heartbeats: AtomicU64::new(0),
        }
    }

    /// speech onset 锚点：首个非静音电平事件（无则 None）
    fn speech_onset(&self) -> Option<Instant> {
        self.level_above_silence.lock().unwrap().first().copied()
    }

    /// 首个非空 partial（首字延迟测量）
    fn first_partial(&self) -> Option<(Instant, String)> {
        self.partials
            .lock()
            .unwrap()
            .iter()
            .find(|(_, t)| !t.trim().is_empty())
            .cloned()
    }

    fn first_final(&self) -> Option<(Instant, String, String)> {
        self.finals.lock().unwrap().first().cloned()
    }
}

impl EventSink for MeasureSink {
    fn audio_level(&self, p: AudioLevelPayload) {
        self.levels.fetch_add(1, Ordering::Relaxed);
        if p.level > SILENCE_RMS {
            self.level_above_silence.lock().unwrap().push(Instant::now());
        }
    }
    fn heartbeat(&self, _p: HeartbeatPayload) {
        self.heartbeats.fetch_add(1, Ordering::Relaxed);
    }
    fn subtitle_partial(&self, p: SubtitlePartialPayload) {
        self.partials
            .lock()
            .unwrap()
            .push((Instant::now(), p.text));
    }
    fn subtitle_line(&self, p: SubtitleLinePayload) {
        self.finals
            .lock()
            .unwrap()
            .push((Instant::now(), p.id, p.source_text));
    }
    fn error(&self, p: ErrorPayload) {
        self.errors.lock().unwrap().push(p);
    }
}

/// 译文采集（ULID 关联回填 + 时刻）
struct MeasureTranslateSink {
    updated: Mutex<Vec<(Instant, String, String)>>, // (时刻, id, 译文)
}

impl TranslateSink for MeasureTranslateSink {
    fn subtitle_updated(&self, p: SubtitleUpdatedPayload) {
        self.updated
            .lock()
            .unwrap()
            .push((Instant::now(), p.id, p.translated_text));
    }
    fn error(&self, _p: ErrorPayload) {}
    fn dropped(&self, _id: &str, _reason: &str) {}
}

// ===== 指标纯函数（本模块单测覆盖）=====

/// P0 指标汇总（serde 可序列化进报告）
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct P0Metrics {
    pub speech_onset_seen: bool,
    pub partial_first_ms: Option<f64>,
    pub final_first_ms: Option<f64>,
    pub translation_backfill_ms: Option<f64>,
    /// 译文是否主体为拉丁字母（zh→en 方向正确性弱校验：译文非中文即通过）
    pub translation_direction_ok: Option<bool>,
}

/// P0 判定（checklist C-2/D-1 口径）
pub fn judge_p0(m: &P0Metrics) -> bool {
    let partial_ok = m.partial_first_ms.map(|v| v <= 1000.0).unwrap_or(false);
    let final_ok = m.final_first_ms.map(|v| v <= 3000.0).unwrap_or(false);
    // 译文回填预热后预算 ≤1s（架构 T03：0.3–0.7s/句 + 余量）
    let translate_ok = m
        .translation_backfill_ms
        .map(|v| v <= 1000.0)
        .unwrap_or(false);
    let direction_ok = m.translation_direction_ok.unwrap_or(false);
    m.speech_onset_seen && partial_ok && final_ok && translate_ok && direction_ok
}

/// zh→en 方向弱校验：译文主体为拉丁字母（排除原样输出的 zh 泄漏）
pub fn looks_translated_to_english(text: &str) -> bool {
    let latin: usize = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let cjk: usize = text
        .chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        .count();
    latin > cjk && latin >= 2
}

// ===== 语音素材生成 =====

/// say Tingting 合成 zh 语音到临时目录，返回路径与文本。
/// 语句选取：口语句 + 无同形拉丁词（避免 ASR 借助混读拉低难度代表性）。
const SPEECH_TEXT: &str = "今天我们讨论实时字幕系统的性能表现";

fn write_speech_audio() -> std::io::Result<(std::path::PathBuf, &'static str)> {
    let path = std::env::temp_dir().join("voxperch-p0-speech.aiff");
    let status = std::process::Command::new("say")
        .args(["-v", "Tingting", "-o"])
        .arg(&path)
        .arg(SPEECH_TEXT)
        .status();
    match status {
        Ok(s) if s.success() => Ok((path, SPEECH_TEXT)),
        _ => Err(std::io::Error::other("say TTS failed")),
    }
}

// ===== harness 主流程 =====

/// 入口（lib.rs run() 在 Builder 之前调用）。永不返回：报告落盘后 _exit。
pub fn run_measure_and_exit() -> ! {
    // 默认报告目录：编译期由 crate 位置推导（src-tauri/../.smoke-artifacts），
    // 不再写死绝对路径——仓库搬家（如 Her/ → workplace/voxperch/）后仍可用。
    // 实际使用时 scripts/p0-measure.sh 总会显式传 VP_SMOKE_REPORT_DIR。
    let report_dir = std::env::var("VP_SMOKE_REPORT_DIR").unwrap_or_else(|_| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../.smoke-artifacts")
            .to_string_lossy()
            .into_owned()
    });
    let started = chrono::Utc::now();
    let mut report = serde_json::json!({
        "kind": "p0-measure",
        "startedAt": started.to_rfc3339(),
        "bundle": is_app_bundle(),
    });

    println!("== P0 自测量 harness（.app 内真实链路）==");
    println!("bundle={}", is_app_bundle());

    // C-1：Speech TCC 授权检查（.app 上下文内合法查询）
    // NotDetermined → 自动触发系统弹窗（Run #16：用户交互从「开 .app→设置窗→授权→重跑」
    // 4 步降为「跑脚本→点一次弹窗」；跑一次脚本即完成 C-1 + C-2 + D-1 全部测量）
    let mut auth = crate::asr::system::authorization_status();
    println!("speech auth: {}", auth.as_str());
    if auth == crate::asr::system::AuthStatus::NotDetermined {
        println!("triggering TCC prompt (等待用户在系统弹窗中点击，最长 180s)…");
        match crate::asr::system::request_authorization_wait(Duration::from_secs(180)) {
            Ok(a) => auth = a,
            Err(e) => {
                // 等待超时或被拒：以最新状态落报告（below 处理）
                let _ = e;
                auth = crate::asr::system::authorization_status();
            }
        }
        println!("speech auth after prompt: {}", auth.as_str());
    }
    report["authStatus"] = auth.as_str().into();
    if auth != crate::asr::system::AuthStatus::Authorized {
        report["result"] = "WAIT_USER".into();
        let reason = match auth {
            crate::asr::system::AuthStatus::Denied => "speech-auth-denied: 已被拒绝。请系统设置 → 隐私与安全性 → 语音识别 → 开启 VoxPerch 后重跑 scripts/p0-measure.sh".to_string(),
            crate::asr::system::AuthStatus::Restricted => "speech-auth-restricted: 系统策略限制（家长控制/MDM），需解除后重跑".to_string(),
            _ => "speech-auth-notDetermined: 180s 内未在系统弹窗点击授权，重跑 scripts/p0-measure.sh 再试一次".to_string(),
        };
        report["waitReason"] = reason.into();
        write_report_and_exit(&report_dir, &report);
    }
    // zh-CN on-device 能力复核（R9 定论应为 true）
    let zh_ondevice = crate::asr::system::locale_ondevice("zh-CN").unwrap_or(false);
    println!("zh-CN on-device: {zh_ondevice}");
    report["zhOnDevice"] = zh_ondevice.into();

    let mut metrics = P0Metrics::default();

    // 管道组装：tap + ASR(zh-CN, system-auto) + embedded 翻译（zh→en）
    let sink = Arc::new(MeasureSink::new());
    let translate_concrete = Arc::new(MeasureTranslateSink {
        updated: Mutex::new(vec![]),
    });
    let translate_sink: Arc<dyn TranslateSink> = translate_concrete.clone();

    // Run #22 修复：此前传 None，.app 上下文下 fallback 链全失效
    // （CARGO_MANIFEST_DIR 是编译期注入、运行时进程环境没有；cwd=/），
    // 必然报 gguf missing——授权打通后首次跑到此步即暴露。
    let model_path = resolve_model_path(bundle_resource_dir().as_deref());
    println!("model: {}", model_path.display());
    report["modelPath"] = model_path.to_string_lossy().to_string().into();
    if !model_path.exists() {
        report["result"] = "FAIL".into();
        report["failReason"] = format!("gguf missing: {}", model_path.display()).into();
        write_report_and_exit(&report_dir, &report);
    }

    let mp = model_path.clone();
    let factory: crate::pipeline::backpressure::EngineFactory = Box::new(move |_kind, sink| {
        let mp2 = mp.clone();
        Ok(TranslateDispatcher::start(EngineKind::Embedded, sink, move || {
            EmbeddedTranslator::load(&mp2)
        }))
    });

    let mut source = create_source(SourceKind::System);
    let mut pipeline = match Pipeline::start(
        source.as_mut(),
        Box::new(SinkShim(Arc::clone(&sink))),
        Some(("zh-CN".to_string(), crate::asr::AsrMode::SystemAuto)),
        Some(TranslateConfig {
            engine: EngineKind::Embedded,
            source_lang: "zh".into(),
            target_lang: "en".into(),
        }),
        translate_sink,
        factory,
    ) {
        Ok(p) => p,
        Err(e) => {
            report["result"] = "FAIL".into();
            report["failReason"] = format!("pipeline start: {e}").into();
            write_report_and_exit(&report_dir, &report);
        }
    };
    println!("pipeline started (zh-CN → en, embedded)");

    // 翻译引擎预热：送 2 句英文 dummy（模型冷加载走这条路径，正式测量句才计时）
    {
        let feeder = pipeline.feeder.lock().unwrap();
        feeder.send("warm-1", "Hello everyone, this is a warmup sentence.");
        feeder.send("warm-2", "The system is preparing its translation model.");
    }
    let warm_start = Instant::now();
    let warm_deadline = warm_start + Duration::from_secs(45);
    while translate_concrete.updated.lock().unwrap().len() < 2 && Instant::now() < warm_deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let warmed = translate_concrete.updated.lock().unwrap().len();
    println!(
        "translate warmup: {warmed}/2 in {:.1}s",
        warm_start.elapsed().as_secs_f64()
    );
    report["warmupTranslated"] = warmed.into();
    report["warmupSecs"] = warm_start.elapsed().as_secs_f64().into();
    if warmed == 0 {
        pipeline.stop();
        report["result"] = "FAIL".into();
        report["failReason"] = "translate warmup failed (0/2 in 45s)".into();
        write_report_and_exit(&report_dir, &report);
    }

    // 生成 zh 语音素材（TTS 先于播放，避免合成耗时混入 onset 锚点）
    let (wav, speech_text) = match write_speech_audio() {
        Ok(v) => v,
        Err(e) => {
            pipeline.stop();
            report["result"] = "FAIL".into();
            report["failReason"] = format!("say TTS unavailable: {e}").into();
            write_report_and_exit(&report_dir, &report);
        }
    };
    println!("speech audio: {}", wav.display());

    // afplay 外放（stdout 重定向防管道写端持有，Run #13 坑）
    let t_play = Instant::now();
    let _ = std::process::Command::new("bash")
        .arg("-c")
        .arg(format!("afplay '{}' >/dev/null 2>&1", wav.display()))
        .spawn();
    std::thread::sleep(Duration::from_millis(150)); // afplay 启动缓冲

    // 观察窗：语音 ~4s + partial/final/译文余量 = 30s
    let window = Duration::from_secs(30);
    while t_play.elapsed() < window {
        std::thread::sleep(Duration::from_millis(100));
        // final 出现且译文配对完成即可提前收卷（warmup 不产 final，无需排除）
        let finals = sink.finals.lock().unwrap().len();
        let updated = translate_concrete.updated.lock().unwrap().len();
        if finals >= 1 && updated > warmed {
            std::thread::sleep(Duration::from_millis(500)); // 尾部余量
            break;
        }
    }

    // ===== 指标计算 =====
    let onset = sink.speech_onset();
    metrics.speech_onset_seen = onset.is_some();
    if let Some(t0) = onset {
        if let Some((tp, text)) = sink.first_partial() {
            metrics.partial_first_ms = Some(tp.duration_since(t0).as_secs_f64() * 1000.0);
            println!(
                "partial first: {:?} ms, text: {text}",
                metrics.partial_first_ms
            );
        }
        if let Some((tf, id, text)) = sink.first_final() {
            metrics.final_first_ms = Some(tf.duration_since(t0).as_secs_f64() * 1000.0);
            println!(
                "final first: {:?} ms, id={id} text: {text}",
                metrics.final_first_ms
            );
            // 译文配对（同 ULID；warmup id 不在 finals 中，天然排除）
            let updated = translate_concrete.updated.lock().unwrap();
            if let Some((tu, _uid, trans)) = updated.iter().find(|(_, i, _)| *i == id) {
                metrics.translation_backfill_ms = Some(tu.duration_since(tf).as_secs_f64() * 1000.0);
                metrics.translation_direction_ok = Some(looks_translated_to_english(trans));
                println!(
                    "translation backfill: {:?} ms, en: {trans}",
                    metrics.translation_backfill_ms
                );
            }
        }
    }

    let errors = sink.errors.lock().unwrap().clone();
    report["metrics"] = serde_json::to_value(&metrics).unwrap_or_default();
    report["events"] = serde_json::json!({
        "levels": sink.levels.load(Ordering::Relaxed),
        "partials": sink.partials.lock().unwrap().len(),
        "finals": sink.finals.lock().unwrap().len(),
        "translatedTotal": translate_concrete.updated.lock().unwrap().len(),
        "heartbeats": sink.heartbeats.load(Ordering::Relaxed),
        "errors": errors.iter().map(|e| e.code.clone()).collect::<Vec<_>>(),
    });
    report["speechText"] = speech_text.into();
    report["finalTexts"] = sink
        .finals
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, t)| t.clone())
        .collect::<Vec<_>>()
        .into();
    report["translations"] = translate_concrete
        .updated
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, t)| t.clone())
        .collect::<Vec<_>>()
        .into();

    pipeline.stop();

    let pass = judge_p0(&metrics) && errors.is_empty();
    report["result"] = if pass { "PASS" } else { "FAIL" }.into();
    if !pass {
        report["failReason"] = format!(
            "judge: onset={} partial={:?}ms final={:?}ms translate={:?}ms dir={:?} errors={}",
            metrics.speech_onset_seen,
            metrics.partial_first_ms,
            metrics.final_first_ms,
            metrics.translation_backfill_ms,
            metrics.translation_direction_ok.map(|b| b.to_string()).unwrap_or_default(),
            errors.len()
        ).into();
    }
    write_report_and_exit(&report_dir, &report);
}

/// Box<dyn EventSink> 适配（Arc 直装 Box 的借用形态差异）
struct SinkShim(Arc<MeasureSink>);
impl EventSink for SinkShim {
    fn audio_level(&self, p: AudioLevelPayload) {
        self.0.audio_level(p)
    }
    fn heartbeat(&self, p: HeartbeatPayload) {
        self.0.heartbeat(p)
    }
    fn subtitle_partial(&self, p: SubtitlePartialPayload) {
        self.0.subtitle_partial(p)
    }
    fn subtitle_line(&self, p: SubtitleLinePayload) {
        self.0.subtitle_line(p)
    }
    fn error(&self, p: ErrorPayload) {
        self.0.error(p)
    }
}

fn is_app_bundle() -> bool {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().contains(".app/"))
        .unwrap_or(false)
}

/// 从 current_exe 推导 .app bundle 的 Resources 目录（macOS 标准布局）：
/// `<app>/Contents/MacOS/<bin>` → `<app>/Contents/Resources`。
/// 非 bundle 上下文（cargo test）返回 None（resolve_model_path 走 dev fallback）。
fn bundle_resource_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // 找 ".app/Contents/MacOS/" 段：取 .app 之前的路径部分 + Contents/Resources
    let s = exe.to_string_lossy();
    let idx = s.find(".app/")?;
    let app_root = &s[..idx + ".app/".len()];
    let resources = std::path::PathBuf::from(format!("{app_root}Contents/Resources"));
    resources.is_dir().then_some(resources)
}

fn write_report_and_exit(dir: &str, report: &serde_json::Value) -> ! {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = std::path::Path::new(dir).join(format!("p0-measure-{stamp}.json"));
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("report dir create failed: {e}");
    }
    match serde_json::to_string_pretty(report) {
        Ok(s) => {
            let _ = std::fs::write(&path, s);
            println!("report: {}", path.display());
        }
        Err(e) => eprintln!("report serialize failed: {e}"),
    }
    println!("P0 RESULT: {}", report["result"].as_str().unwrap_or("?"));
    // llama.cpp Metal 析构 abort 规避（stress_smoke 同款）
    unsafe { libc::_exit(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_check_latin_vs_cjk() {
        assert!(looks_translated_to_english(
            "Today we discussed the performance of real-time subtitles"
        ));
        assert!(!looks_translated_to_english("今天我们讨论实时字幕系统的性能表现"));
        assert!(looks_translated_to_english("Hello world")); // 短但有效
        assert!(!looks_translated_to_english("123")); // 无字母不认可
        assert!(!looks_translated_to_english("...")); // 纯符号不认可
    }

    #[test]
    fn judge_p0_thresholds() {
        let ok = P0Metrics {
            speech_onset_seen: true,
            partial_first_ms: Some(850.0),
            final_first_ms: Some(2200.0),
            translation_backfill_ms: Some(650.0),
            translation_direction_ok: Some(true),
        };
        assert!(judge_p0(&ok));

        let slow_partial = P0Metrics {
            partial_first_ms: Some(1200.0),
            ..ok.clone()
        };
        assert!(!judge_p0(&slow_partial));

        let no_onset = P0Metrics {
            speech_onset_seen: false,
            ..ok.clone()
        };
        assert!(!judge_p0(&no_onset));

        let wrong_dir = P0Metrics {
            translation_direction_ok: Some(false),
            ..ok
        };
        assert!(!judge_p0(&wrong_dir));
    }

    #[test]
    fn missing_metrics_fail_judgement() {
        assert!(!judge_p0(&P0Metrics::default()));
        let only_onset = P0Metrics {
            speech_onset_seen: true,
            ..Default::default()
        };
        assert!(!judge_p0(&only_onset));
    }

    #[test]
    fn bundle_resource_dir_derivation() {
        // 纯函数级：路径推导逻辑（非 bundle 上下文 None；构造 bundle 形态路径的推导正确性）
        // cargo test 下 current_exe 在 target/debug/deps，不含 .app/ → None
        if std::env::current_exe()
            .map(|p| p.to_string_lossy().contains(".app/"))
            .unwrap_or(false)
        {
            let d = bundle_resource_dir().expect("bundle ctx");
            assert!(d.ends_with("Contents/Resources"));
        } else {
            assert!(bundle_resource_dir().is_none());
        }
    }
}
