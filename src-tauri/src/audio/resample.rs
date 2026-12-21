//! 变长 f32 mono 输入 → 固定大小分块 → 带抗混叠低通的 16 kHz 重采样。
//! 一次回调可能远大于一个处理块，只缓存尚未凑满一块的尾部。

use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

/// 48 kHz 下约 10.7 ms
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

pub struct ResampleStage {
    resampler: SincFixedIn<f32>,
    pending: Vec<f32>,
    out_buf: Vec<f32>,
}

impl ResampleStage {
    pub fn new(src_rate: usize, dst_rate: usize) -> Self {
        assert!(src_rate > 0 && dst_rate > 0, "rates must be positive");
        // 纯多项式抽样会把 8 kHz 以上的系统音乐、效果音折叠进语音频段。
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.90,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 64,
            window: WindowFunction::BlackmanHarris2,
        };
        let ratio = dst_rate as f64 / src_rate as f64;
        let resampler = SincFixedIn::<f32>::new(ratio, 1.0, params, IN_CHUNK, 1)
            .expect("SincFixedIn construct");
        let out_buf = vec![0.0; resampler.output_frames_max()];
        Self {
            resampler,
            pending: Vec::with_capacity(IN_CHUNK),
            out_buf,
        }
    }

    /// 输入不定长 f32 mono 块，返回本次产出的 16kHz 帧（可能为空）
    pub fn process(&mut self, mut input: &[f32]) -> Result<Vec<f32>, ResamplerError> {
        let blocks = (self.pending.len() + input.len()) / IN_CHUNK;
        let mut out = Vec::with_capacity(blocks * self.out_buf.len());
        while !input.is_empty() {
            let n = input.len().min(IN_CHUNK - self.pending.len());
            self.pending.extend_from_slice(&input[..n]);
            input = &input[n..];
            if self.pending.len() < IN_CHUNK {
                break;
            }
            let result = self.resampler.process_into_buffer(
                &[self.pending.as_slice()],
                &mut [self.out_buf.as_mut_slice()],
                None,
            );
            self.pending.clear();
            let (used, written) = result.map_err(|e| ResamplerError::Process(e.to_string()))?;
            debug_assert_eq!(used, IN_CHUNK);
            out.extend_from_slice(&self.out_buf[..written]);
        }
        Ok(out)
    }

    /// 缓冲内未凑满块的残余帧数（诊断用）
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TARGET_RATE;

    fn sine(rate: usize, hz: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|sample| (sample as f32 / rate as f32 * 2.0 * std::f32::consts::PI * hz).sin())
            .collect()
    }

    #[test]
    fn large_io_callbacks_preserve_every_frame_across_chunk_boundaries() {
        let input = sine(48_000, 440.0, 16_384 + 317);
        let mut reference = ResampleStage::new(48_000, TARGET_RATE);
        let expected: Vec<_> = input
            .chunks(256)
            .flat_map(|part| reference.process(part).unwrap())
            .collect();
        let mut stage = ResampleStage::new(48_000, TARGET_RATE);
        assert!(stage.process(&input[..317]).unwrap().is_empty());
        let actual = stage.process(&input[317..]).unwrap();
        assert_eq!(actual.len(), expected.len());
        assert_eq!(actual, expected);
        assert_eq!(stage.pending(), 317);
    }

    #[test]
    fn out_of_band_audio_does_not_alias_into_speech() {
        let mut stage = ResampleStage::new(48_000, TARGET_RATE);
        let out = stage.process(&sine(48_000, 12_000.0, 2048)).unwrap();
        // 12kHz 若直接抽样会折叠成 4kHz，干扰送给识别器的音频。
        let steady = &out[128..];
        let rms = (steady.iter().map(|s| s * s).sum::<f32>() / steady.len() as f32).sqrt();
        assert!(rms < 0.01, "rms={rms}");
    }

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
        // 构造即验证比率合法
        drop(stage);
    }
}
