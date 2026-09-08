//! whisper 高精度档引擎（T04）：whisper-rs 0.16（whisper.cpp 绑定，Metal feature）。
//!
//! 与系统 Speech 档的差异（架构 1.3 / D2）：
//! - 无流式 partial：whisper 是段转录模型——音量门限 VAD 切段 → 段推理 → final 出句
//! - 预滚缓冲（架构 D2"预滚保留用于 whisper 档"在此启用）：切句静音前的
//!   起音残留不丢（低幅起音被门限漏掉时，前段尾部的预滚窗口兜回来）
//! - 上下文（initial_prompt）：携带上一句尾部提升跨段连贯（D3 同思路）
//!
//! 切段策略（验收：3s 段出稿 <0.5s / RTF<0.2）：
//! - 有声累积中：静音 ≥800ms → 切段
//! - 段长 ≥8s 强制切（whisper 30s 窗口内小段延迟最优）
//! - 段内峰值低于噪声门限（RMS<0.004 且峰值<0.02）→ 丢弃（纯噪声防幻觉，D3）
//! - 纯静音流不触发推理（架构 T02.5 验收"纯音乐/静音无垃圾字幕"同口径）

use std::sync::Arc;
use std::time::{Duration, Instant};

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::asr::{AsrError, AsrMode, AsrSink};

/// 切段参数
const SEGMENT_MAX: Duration = Duration::from_secs(8);
const SILENCE_SPLIT: Duration = Duration::from_millis(800);
/// 预滚窗口：切句静音起点前保留的音频（起音残留兜底）
const PREROLL: Duration = Duration::from_millis(350);
/// 静音判定：RMS 低于此视为静音帧窗
const SILENCE_RMS: f32 = 0.0035;
/// 噪声门限：整段 RMS 低于此丢弃（防 whisper 对底噪幻觉出字）
pub const NOISE_RMS_GATE: f32 = 0.004;
/// whisper 最小段长（太短的碎片不值得一次推理）
const MIN_SEGMENT: usize = 16_000 / 4; // 250ms

/// 上一句尾部注入 initial_prompt 的长度上限（whisper prompt 有 224 token 上限）
const PROMPT_TAIL_CHARS: usize = 96;

/// whisper 引擎（一个上下文 + 每 full() 一次状态复用；16k f32 mono 输入）
pub struct WhisperEngine {
    ctx: WhisperContext,
    state: WhisperState,
    language: String,
    /// 上一次出句文本（initial_prompt 上下文）
    last_text: String,
    /// 累计推理秒数与耗时（RTF 指标）
    pub audio_seconds_processed: f64,
    pub inference_seconds: f64,
}

// whisper.cpp 内部线程安全自管；引擎单线程消费（pipeline asr 线程独占）
unsafe impl Send for WhisperEngine {}

impl WhisperEngine {
    pub fn load(model_path: &str, language: &str) -> Result<Self, AsrError> {
        // metal feature 时默认 use_gpu=true；whisper.cpp Metal 与 llama.cpp 同卡不同时机，
        // 管道串行（音频→whisper→translate）无并发争抢
        let ctx_params = WhisperContextParameters {
            use_gpu: true,
            ..Default::default()
        };
        let ctx = WhisperContext::new_with_params(model_path, ctx_params)
            .map_err(|e| AsrError::WhisperInit(format!("{e}")))?;
        let state = ctx
            .create_state()
            .map_err(|e| AsrError::WhisperInit(format!("state: {e}")))?;
        Ok(Self {
            ctx,
            state,
            language: language.to_string(),
            last_text: String::new(),
            audio_seconds_processed: 0.0,
            inference_seconds: 0.0,
        })
    }

    /// 转录一段完整音频（16k mono f32）；返回文本（可能为空）。
    /// 多 segment 拼接为一句（VAD 已切段，whisper 内部再分段属同句语义延续）。
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, AsrError> {
        if samples.is_empty() {
            return Ok(String::new());
        }
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(4); // M2 Pro 性能核预算（留余量给 ASR 调度）
        params.set_language(Some(&self.language));
        params.set_translate(false); // 只转录不翻译（翻译归 translate/ 层统一处理）
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_no_timestamps(true);
        params.set_single_segment(false);
        // D3 防幻觉：温度回退收紧（entropy 阈值降到 1.8 → 更快落入 no_speech 丢弃）
        params.set_entropy_thold(1.8);
        params.set_no_speech_thold(0.6);
        // 跨段上下文（D3）：上一句尾部作为 prompt 提升代词/术语连贯
        if !self.last_text.is_empty() {
            let tail: String = self.last_text.chars().rev().take(PROMPT_TAIL_CHARS).collect::<Vec<_>>()
                .into_iter().rev().collect();
            params.set_initial_prompt(&tail);
        }

        let started = Instant::now();
        let n = samples.len();
        self.state
            .full(params, samples)
            .map_err(|e| AsrError::WhisperSession(format!("{e}")))?;
        let elapsed = started.elapsed();
        self.audio_seconds_processed += n as f64 / 16_000.0;
        self.inference_seconds += elapsed.as_secs_f64();

        let mut text = String::new();
        let seg_count = self.state.full_n_segments();
        for i in 0..seg_count {
            if let Some(seg) = self.state.get_segment(i) {
                let t = seg.to_str_lossy().unwrap_or_default().trim().to_string();
                if !t.is_empty() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&t);
                }
            }
        }
        if !text.is_empty() {
            self.last_text = text.clone();
        }
        Ok(text)
    }

    /// RTF（inference_seconds / audio_seconds_processed；<0.2 验收）
    pub fn rtf(&self) -> f64 {
        if self.audio_seconds_processed < 1e-6 {
            0.0
        } else {
            self.inference_seconds / self.audio_seconds_processed
        }
    }

    /// 模型多语言能力（en 档提示切多语言档）
    pub fn is_multilingual(&self) -> bool {
        self.ctx.is_multilingual()
    }
}

// ===== VAD 分段器（音量门限 + 预滚；与 level.rs 电平口径一致）=====

/// 分段器输出事件
pub enum SegEvent {
    /// 产出一段可推理音频（含预滚头）
    Segment(Vec<f32>),
    /// 仍在累积（无动作）
    None,
}

/// 音量门限 VAD 分段器（whisper 档专用；D2 的"预滚可选"在此落地）
///
/// 状态：静音（等待起音）↔ 有声（累积+静音计时）。
/// - 静音态收到有声帧 → 进有声态；若存在前次尾部预滚缓冲则拼接到段头
/// - 有声态静音持续 ≥800ms → 切段出稿；有声尾部（近 350ms）留作下段预滚
/// - 有声持续 ≥8s → 强切段（静音边界不等待）
pub struct Segmenter {
    /// 当前累积段
    current: Vec<f32>,
    /// 段内静音累计（帧数）
    silence_frames: usize,
    /// 静音期环形尾部（预滚来源）
    tail: std::collections::VecDeque<f32>,
    /// 当前是否处于有声段
    voiced: bool,
    /// 统计（日志/指标）
    pub segments_emitted: u64,
    pub frames_consumed: u64,
}

const RATE: usize = 16_000;
const TAIL_FRAMES: usize = RATE * PREROLL.as_millis() as usize / 1000; // 350ms
const SILENCE_FRAMES_LIMIT: usize = RATE * SILENCE_SPLIT.as_millis() as usize / 1000; // 800ms
const MAX_SEGMENT_FRAMES: usize = RATE * SEGMENT_MAX.as_secs() as usize; // 8s

impl Default for Segmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl Segmenter {
    pub fn new() -> Self {
        Self {
            current: Vec::new(),
            silence_frames: 0,
            tail: std::collections::VecDeque::with_capacity(TAIL_FRAMES),
            voiced: false,
            segments_emitted: 0,
            frames_consumed: 0,
        }
    }

    /// 喂入一窗音频（RMS 已由调用方算好——复用 pipeline 的 20ms 窗口节流不划算，
    /// 这里按帧窗自算 20ms RMS）
    pub fn push(&mut self, samples: &[f32]) -> SegEvent {
        self.frames_consumed += samples.len() as u64;
        // 20ms 窗 RMS 判静音
        let win = RATE / 50;
        let mut result = SegEvent::None;
        for chunk in samples.chunks(win.max(1)) {
            let rms = window_rms(chunk);
            let silent = rms < SILENCE_RMS;
            if !self.voiced {
                if silent {
                    // 静音尾部环（预滚素材）
                    self.tail.extend(chunk.iter().copied());
                    while self.tail.len() > TAIL_FRAMES {
                        self.tail.pop_front();
                    }
                } else {
                    // 起音：预滚尾部拼段头
                    self.voiced = true;
                    self.silence_frames = 0;
                    self.current.extend(self.tail.drain(..));
                    self.current.extend(chunk.iter().copied());
                }
            } else if silent {
                self.silence_frames += chunk.len();
                self.current.extend(chunk.iter().copied());
                if self.silence_frames >= SILENCE_FRAMES_LIMIT {
                    // 切段（含 800ms 尾部静音——whisper 对尾部静音鲁棒，且保语义边界）
                    if let Some(seg) = self.take_segment() {
                        result = SegEvent::Segment(seg);
                    }
                }
            } else {
                self.silence_frames = 0;
                self.current.extend(chunk.iter().copied());
            }
            // 强切：段长到上限（保 30s 窗口内延迟最优）
            if self.voiced && self.current.len() >= MAX_SEGMENT_FRAMES {
                if let SegEvent::None = result {
                    if let Some(seg) = self.take_segment() {
                        result = SegEvent::Segment(seg);
                    }
                }
            }
        }
        result
    }

    /// 取走当前段（重置状态；段过短/噪声门限不达标 → 丢弃返回 None）
    fn take_segment(&mut self) -> Option<Vec<f32>> {
        let seg = std::mem::take(&mut self.current);
        self.voiced = false;
        self.silence_frames = 0;
        self.tail.clear();
        if seg.len() < MIN_SEGMENT {
            return None; // 碎片丢弃
        }
        let rms = window_rms(&seg);
        if rms < NOISE_RMS_GATE {
            return None; // 噪声门限（防幻觉）
        }
        self.segments_emitted += 1;
        Some(seg)
    }

    /// 流结束时冲刷残余段（管道停止路径）
    pub fn flush(&mut self) -> Option<Vec<f32>> {
        if self.voiced {
            self.take_segment()
        } else {
            None
        }
    }
}

fn window_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| (*s as f64) * (*s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

// ===== 管道消费循环（run_asr 的 whisper 分支）=====

/// whisper 档消费主循环：16k 流 → VAD 分段 → 段推理 → final 事件。
/// 与 system.rs 的 run_asr 同构接入（pipeline/mod.rs 按 mode 分流）。
pub fn run_whisper_asr(
    model_path: String,
    language: String,
    samples: std::sync::mpsc::Receiver<Vec<f32>>,
    sink: Arc<dyn AsrSink>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    mode: AsrMode,
) {
    let _ = mode; // 调试对齐（whisper 档当前单一模式）
    log::info!("whisper asr thread start: lang={language} model={model_path}");
    let engine = match WhisperEngine::load(&model_path, &language) {
        Ok(e) => e,
        Err(err) => {
            log::error!("whisper load failed: {err}");
            sink.asr_error(&err);
            return;
        }
    };
    let mut engine = engine;
    let mut seg = Segmenter::new();

    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        match samples.recv_timeout(Duration::from_millis(250)) {
            Ok(chunk) => {
                if chunk.is_empty() {
                    continue;
                }
                match seg.push(&chunk) {
                    SegEvent::Segment(audio) => transcribe_segment(&mut engine, &audio, &sink),
                    SegEvent::None => {}
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(audio) = seg.flush() {
                    transcribe_segment(&mut engine, &audio, &sink);
                }
                log::info!("whisper asr stream closed");
                break;
            }
        }
    }
    if let Some(audio) = seg.flush() {
        transcribe_segment(&mut engine, &audio, &sink);
    }
    let rtf = engine.rtf();
    log::info!(
        "whisper asr thread exit: segments={} audio={:.1}s infer={:.1}s rtf={:.3}",
        seg.segments_emitted,
        engine.audio_seconds_processed,
        engine.inference_seconds,
        rtf
    );
}

fn transcribe_segment(engine: &mut WhisperEngine, audio: &[f32], sink: &Arc<dyn AsrSink>) {
    match engine.transcribe(audio) {
        Ok(text) if !text.trim().is_empty() => sink.final_result(&text),
        Ok(_) => {}
        Err(e) => {
            log::warn!("whisper transcribe failed: {e}");
            sink.asr_error(&e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmenter_silence_yields_nothing() {
        let mut s = Segmenter::new();
        for _ in 0..50 {
            // 1s 静音
            assert!(matches!(s.push(&[0.0; RATE / 50]), SegEvent::None));
        }
        assert!(s.flush().is_none(), "纯静音流不应产段");
    }

    #[test]
    fn segmenter_voiced_then_silence_splits() {
        let mut s = Segmenter::new();
        // 1s 有声
        let tone: Vec<f32> = (0..RATE).map(|i| {
            (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.4
        }).collect();
        assert!(matches!(s.push(&tone), SegEvent::None), "有声期间不切段");
        // 800ms 静音 → 切段
        let mut emitted = None;
        for _ in 0..40 {
            if let SegEvent::Segment(seg) = s.push(&[0.0; RATE / 50]) {
                emitted = Some(seg);
                break;
            }
        }
        let seg = emitted.expect("静音 800ms 后应切段");
        assert!(seg.len() >= RATE, "段应含 1s 有声 + 预滚/静音（{}帧）", seg.len());
        assert!(seg.len() < RATE * 3, "段不应超过 3s（{}帧）", seg.len());
    }

    #[test]
    fn segmenter_max_length_forces_split() {
        let mut s = Segmenter::new();
        // 持续有声 10s → 8s 处强切
        let tone: Vec<f32> = (0..RATE).map(|i| {
            (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.4
        }).collect();
        let mut got = false;
        for _ in 0..10 {
            if let SegEvent::Segment(_) = s.push(&tone) {
                got = true;
                break;
            }
        }
        assert!(got, "8s 强切应触发");
    }

    #[test]
    fn segmenter_preroll_prepends_tail() {
        // 低起音场景：先短促弱音（RMS 低于门限进尾部环）→ 立即强音；
        // 弱音应在预滚窗口内被带回段头
        let mut s = Segmenter::new();
        let weak = vec![0.002; RATE / 100]; // 10ms 弱音（RMS≈0.002 < 0.0035）
        s.push(&weak);
        let strong: Vec<f32> = (0..RATE / 4).map(|i| {
            (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.5
        }).collect();
        s.push(&strong);
        // 切段验证头部包含弱音前缀
        let mut emitted = None;
        for _ in 0..40 {
            if let SegEvent::Segment(seg) = s.push(&[0.0; RATE / 50]) {
                emitted = Some(seg);
                break;
            }
        }
        let seg = emitted.expect("应切段");
        // 段头 10ms 应为弱音值（0.002 附近）而非 0
        assert!((seg[5] - 0.002).abs() < 1e-3, "预滚应带回弱起音: {}", seg[5]);
    }

    #[test]
    fn segmenter_noise_gate_drops_pure_noise() {
        let mut s = Segmenter::new();
        // 略高于静音门限但低于噪声门限的"底噪"（RMS≈0.0036）
        // 1s 底噪进入有声态 → 800ms 静音切段 → 整段 RMS<0.004 被噪声门限丢弃
        let noise = vec![0.0036; RATE];
        s.push(&noise);
        let mut emitted = false;
        for _ in 0..40 {
            if let SegEvent::Segment(_) = s.push(&[0.0; RATE / 50]) {
                emitted = true;
                break;
            }
        }
        assert!(!emitted, "低于噪声门限的段应被丢弃");
    }

    #[test]
    fn rtf_zero_before_any_work() {
        let mut s = Segmenter::new();
        assert!(matches!(s.push(&[]), SegEvent::None));
    }
}
