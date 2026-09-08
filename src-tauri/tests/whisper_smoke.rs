//! T04 whisper 高精度档冒烟（真实模型 + 真实语音；仅本机手动跑）：
//!
//! `cargo test --test whisper_smoke -- --ignored --nocapture`
//!
//! 验收面（对应架构 T04 验收标准）：
//! 1. 真实模型加载（ggml-base.bin，Metal GPU）
//! 2. VAD 分段 → 段转录出真实文本（本机 TTS 生成素材）
//! 3. RTF < 0.2（3s 段出稿 <0.5s 验收的口径同源）
//!
//! 素材：say(1) TTS 生成 16k mono wav（"The quick brown fox..."）；
//! 模型：/tmp/ls-whisper-smoke/ggml-base.bin（SHA256 已校验的 HF 官方 base 模型）。
//! 若素材/模型不存在则 skip（非本机环境不误报）。

use std::sync::Arc;
use std::time::Instant;

use live_subtitles_lib::asr::{AsrError, AsrMode, AsrSink};
use live_subtitles_lib::asr::whisper::WhisperEngine;

const MODEL: &str = "/tmp/ls-whisper-smoke/ggml-base.bin";
const WAV: &str = "/tmp/ls-whisper-smoke/sample.wav";

/// 极简 RIFF/PCM 16-bit 解析（测试专用；产物固定为 LEI16 mono 16k）
fn read_wav_mono_16k(path: &str) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap_or_default();
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return vec![];
    }
    // 遍历 chunk 找 data
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if id == b"data" {
            let start = pos + 8;
            let end = (start + size).min(bytes.len());
            return bytes[start..end]
                .chunks(2)
                .map(|c| {
                    let s = i16::from_le_bytes([c[0], c[1]]);
                    s as f32 / 32768.0
                })
                .collect();
        }
        pos += 8 + size + (size & 1); // chunk 对齐
    }
    vec![]
}

#[derive(Default)]
struct CollectSink {
    finals: std::sync::Mutex<Vec<String>>,
    errors: std::sync::Mutex<Vec<String>>,
}

impl AsrSink for CollectSink {
    fn partial(&self, _s: &str) {}
    fn final_result(&self, s: &str) {
        self.finals.lock().unwrap().push(s.to_string());
    }
    fn asr_error(&self, e: &AsrError) {
        self.errors.lock().unwrap().push(format!("{e}"));
    }
}

#[test]
#[ignore = "需本机模型+音频素材（say 生成）；见文件头注释"]
fn whisper_engine_real_model_smoke() {
    if !std::path::Path::new(MODEL).exists() || !std::path::Path::new(WAV).exists() {
        eprintln!("SKIP: {MODEL} 或 {WAV} 不存在");
        return;
    }
    let samples = read_wav_mono_16k(WAV);
    assert!(!samples.is_empty(), "wav 解析失败");
    let duration = samples.len() as f64 / 16000.0;
    println!("素材时长 {duration:.2}s（{} 帧）", samples.len());

    // 1. 模型加载（冷启动）
    let t0 = Instant::now();
    let mut engine = WhisperEngine::load(MODEL, "en").expect("模型加载");
    println!("模型加载 {:.2}s multilingual={}", t0.elapsed().as_secs_f64(), engine.is_multilingual());
    assert!(engine.is_multilingual(), "base 模型应多语言");

    // 2. 段转录（整段素材一次喂入——VAD 分段由 pipeline 层覆盖，此处测引擎出稿质量）
    let t1 = Instant::now();
    let text = engine.transcribe(&samples).expect("转录");
    let infer = t1.elapsed().as_secs_f64();
    println!("转录耗时 {infer:.2}s → {text:?}");
    println!("RTF={:.3}（验收 <0.2）", engine.rtf());
    assert!(!text.trim().is_empty(), "应转录出文本");
    // 本机 TTS 素材固定：宽松断言（大小写不敏感关键词覆盖）
    let lower = text.to_lowercase();
    let hits = ["quick", "brown", "fox", "lazy", "dog"]
        .iter()
        .filter(|k| lower.contains(*k))
        .count();
    println!("关键词命中 {hits}/5");
    assert!(hits >= 4, "转录质量：至少 4/5 关键词命中，实际 {text:?}");

    // 3. 第二段（initial_prompt 上下文链路）+ RTF 验收
    let t2 = Instant::now();
    let text2 = engine.transcribe(&samples).expect("二次转录");
    let infer2 = t2.elapsed().as_secs_f64();
    println!("二次转录 {infer2:.2}s → {text2:?}");
    assert!(!text2.trim().is_empty());
    assert!(engine.rtf() < 0.2, "RTF {:.3} 应 <0.2", engine.rtf());

    // 4. sink 集成冒烟（run_whisper_asr 的出稿路径——transcribe_segment 同路径）
    let sink = Arc::new(CollectSink::default());
    let s2 = Arc::clone(&sink);
    let (_tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
    drop(_tx); // 立即断流 → flush 路径退出
    live_subtitles_lib::asr::whisper::run_whisper_asr(
        MODEL.to_string(),
        "en".to_string(),
        rx,
        s2,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        AsrMode::Whisper,
    );
    // 断流 flush：无有声段 → 无 final（只验证线程干净退出不 panic）
    println!("run_whisper_asr 断流路径干净退出，errors={:?}", sink.errors.lock().unwrap());
    assert!(sink.errors.lock().unwrap().is_empty());
}
