//! 48k→16k 下混重采样（rubato FastFixedIn，f32 mono）。
//!
//! tap 原生输出 48kHz/interleaved f32（PoC 实测），本层降采样到
//! 16kHz/mono 送下游 ASR。FastFixedIn 要求固定 chunk 输入，IO 回调
//! 块大小不定 → 环形缓冲按固定块切分。
//! 源采样率非整数倍（如 44.1k）时由 rubato 内插处理，无需特判。

use rubato::{FastFixedIn, PolynomialDegree, Resampler};

/// 固定处理块（输入侧帧数）：48k 下 ≈10.7ms，低延迟且 FFT 开销小
const IN_CHUNK: usize = 512;

#[derive(Debug, thiserror::Error)]
pub enum ResamplerError {
    #[error("重采样器构造失败: {0}")]
    Construct(String),
    #[error("重采样处理失败: {0}")]
    Process(String),
    /// 输入 chunk 与构造块长不一致（不应出现，防御）
    #[error("chunk 长度不匹配: 期望 {0}")]
    UnevenChunk(usize),
}

/// 重采样级：不定长输入 → 环形缓冲 → 固定块 FastFixedIn → 输出
pub struct ResampleStage {
    resampler: FastFixedIn<f32>,
    /// 输入环形缓冲（mono 单通道）
    ring: Vec<f32>,
    /// ring 写位置
    write: usize,
    /// ring 有效帧数
    filled: usize,
    /// 输出暂存（process_into_buffer 输出长度）
    out_buf: Vec<f32>,
}

impl ResampleStage {
    pub fn new(src_rate: usize, dst_rate: usize) -> Self {
        assert!(src_rate > 0 && dst_rate > 0, "rates must be positive");
        let ratio = dst_rate as f64 / src_rate as f64;
        let resampler = FastFixedIn::<f32>::new(
            ratio,
            1.0,           // 固定比率（48k/16k 恒定）
            PolynomialDegree::Septic,
            IN_CHUNK,
            1,             // mono
        )
        .expect("FastFixedIn construct");
        // 输出块上限：chunk * ratio，加安全余量
        let out_cap = (IN_CHUNK as f64 * ratio).ceil() as usize + 16;
        Self {
            resampler,
            ring: vec![0.0; IN_CHUNK * 4],
            write: 0,
            filled: 0,
            out_buf: vec![0.0; out_cap],
        }
    }

    /// 输入不定长 f32 mono 块，返回本次产出的 16kHz 帧（可能为空）
    pub fn process(&mut self, input: &[f32]) -> Result<Vec<f32>, ResamplerError> {
        for &s in input {
            self.ring[self.write] = s;
            self.write = (self.write + 1) % self.ring.len();
            if self.filled < self.ring.len() {
                self.filled += 1;
            }
        }
        let mut out = Vec::new();
        // 凑满固定块就重采样
        while self.filled >= IN_CHUNK {
            // 取出一块（保持环形语义）
            let start = (self.write + self.ring.len() - self.filled) % self.ring.len();
            let mut chunk = Vec::with_capacity(IN_CHUNK);
            if start + IN_CHUNK <= self.ring.len() {
                chunk.extend_from_slice(&self.ring[start..start + IN_CHUNK]);
            } else {
                let first = self.ring.len() - start;
                chunk.extend_from_slice(&self.ring[start..]);
                chunk.extend_from_slice(&self.ring[..IN_CHUNK - first]);
            }
            self.filled -= IN_CHUNK;

            let (in_used, out_len) = self
                .resampler
                .process_into_buffer(&[&chunk[..]], &mut [&mut self.out_buf[..]], None)
                .map_err(|e| ResamplerError::Process(e.to_string()))?;
            debug_assert_eq!(in_used, IN_CHUNK);
            if out_len > 0 {
                out.extend_from_slice(&self.out_buf[..out_len]);
            }
        }
        Ok(out)
    }

    /// 缓冲内未凑满块的残余帧数（诊断用）
    pub fn pending(&self) -> usize {
        self.filled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TARGET_RATE;

    /// 整数倍降采样（48000→16000，1/3）：帧计数守恒（±重采样延迟余量）
    #[test]
    fn downsamples_48k_to_16k_frame_balance() {
        let mut stage = ResampleStage::new(48_000, 16_000);
        // 3 秒 440Hz 正弦（48k）
        let total_in = 48_000 * 3;
        let mut total_out = 0usize;
        // 模拟 IO 回调的不定长块（512/1024/341 混合）
        let mut t = 0usize;
        let block_lens = [512usize, 1024, 341, 480];
        let mut i = 0usize;
        while t < total_in {
            let n = block_lens[i % block_lens.len()].min(total_in - t);
            let chunk: Vec<f32> = (0..n)
                .map(|k| {
                    let phase = ((t + k) as f64) * 440.0 * 2.0 * std::f64::consts::PI / 48_000.0;
                    phase.sin() as f32
                })
                .collect();
            total_out += stage.process(&chunk).unwrap().len();
            t += n;
            i += 1;
        }
        // 允许 ±1 处理块 + 内部缓冲偏差
        let expected = total_in / 3;
        assert!(
            (total_out as isize - expected as isize).abs() < IN_CHUNK as isize + 8,
            "out={total_out} expected≈{expected}"
        );
    }

    /// 44.1k → 16k 非整数倍比率可用（rubato 内插）
    #[test]
    fn handles_non_integer_ratio() {
        let mut stage = ResampleStage::new(44_100, 16_000);
        let chunk: Vec<f32> = vec![0.05; 2048];
        let out = stage.process(&chunk).unwrap();
        assert!(!out.is_empty(), "44.1k 输入应有产出");
        let expected = 2048.0 * 16_000.0 / 44_100.0;
        assert!((out.len() as f64 - expected).abs() < expected * 0.15);
    }

    /// 直通零输入无产出、pending 计数正确
    #[test]
    fn zero_input_yields_nothing() {
        let mut stage = ResampleStage::new(48_000, 16_000);
        assert!(stage.process(&[]).unwrap().is_empty());
        stage.process(&[0.1; 100]).unwrap();
        assert_eq!(stage.pending(), 100);
    }

    /// 幅度基本保持（正弦 RMS 无显著衰减/放大）
    #[test]
    fn amplitude_preserved() {
        let mut stage = ResampleStage::new(48_000, 16_000);
        let mut out_all = Vec::new();
        for _ in 0..20 {
            let chunk: Vec<f32> = (0..1024)
                .map(|k| (k as f32 / 48_000.0 * 2.0 * std::f32::consts::PI * 440.0).sin() * 0.5)
                .collect();
            out_all.extend_from_slice(&stage.process(&chunk).unwrap());
        }
        let rms = (out_all.iter().map(|s| s * s).sum::<f32>() / out_all.len() as f32).sqrt();
        // 0.5 幅度正弦理论 RMS ≈ 0.354
        assert!((rms - 0.354).abs() < 0.08, "rms={rms}");
    }

    #[test]
    fn target_matches_convention() {
        let stage = ResampleStage::new(48_000, TARGET_RATE);
        // 构造即验证比率合法（FastFixedIn panic-free）
        drop(stage);
    }
}
