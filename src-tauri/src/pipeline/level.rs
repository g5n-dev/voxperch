//! 电平检测（架构 2.1 Level 节点：UI 波形反馈 + 静音省流 + 心跳诊断）。
//!
//! v0.2 起 VAD 断句职责弱化（D2）：本模块只算 RMS 电平，
//! 按 20Hz 节流推送 audio-level 事件（前端波形条）。

use std::time::{Duration, Instant};

/// 电平推送节流间隔（20Hz：波形流畅且事件量可控）
pub const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(50);

/// 静音判定阈值（RMS 低于此值视为静音；心跳诊断"有声但无字幕"排查用）
pub const SILENCE_RMS_THRESHOLD: f32 = 1e-3;

/// 电平检测器：累计 16k mono 帧，按节流间隔产出 RMS（0.0–1.0）
#[derive(Debug)]
pub struct LevelDetector {
    last_emit: Option<Instant>,
    /// 自上次产出后的平方和与帧数（RMS 分子分母）
    sum_squares: f64,
    frames: u64,
    window_seconds: f64,
    last_level: f32,
    /// 累计静音时长（诊断）
    silent_seconds_total: f64,
    /// 累计音频时长
    audio_seconds_total: f64,
}

impl Default for LevelDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl LevelDetector {
    pub fn new() -> Self {
        Self {
            last_emit: None,
            sum_squares: 0.0,
            frames: 0,
            window_seconds: 0.0,
            last_level: 0.0,
            silent_seconds_total: 0.0,
            audio_seconds_total: 0.0,
        }
    }

    /// 喂入 16k mono 帧；返回 Some(level) 表示到达节流点应推送事件
    pub fn push(&mut self, samples: &[f32], rate: usize) -> Option<f32> {
        if samples.is_empty() || rate == 0 {
            return None;
        }
        let dur = samples.len() as f64 / rate as f64;
        self.window_seconds += dur;
        self.audio_seconds_total += dur;
        for &s in samples {
            self.sum_squares += (s as f64) * (s as f64);
        }
        self.frames += samples.len() as u64;

        let now = Instant::now();
        let due = match self.last_emit {
            None => true,
            Some(t) => now.duration_since(t) >= LEVEL_EMIT_INTERVAL,
        };
        if !due {
            return None;
        }
        self.last_emit = Some(now);
        // 每次推送后独立开窗，避免播放越久，静音时电平回落越慢。
        self.last_level = self.take_level();
        Some(self.last_level)
    }

    /// 当前窗口 RMS（0.0–1.0，钳制）
    pub fn current_level(&self) -> f32 {
        if self.frames == 0 {
            return self.last_level;
        }
        let rms = (self.sum_squares / self.frames as f64).sqrt() as f32;
        rms.clamp(0.0, 1.0)
    }

    /// 取走当前窗口（产出事件后重置累计，避免长期平均稀释瞬时变化）
    pub fn take_level(&mut self) -> f32 {
        let lvl = self.current_level();
        self.sum_squares = 0.0;
        self.frames = 0;
        if lvl < SILENCE_RMS_THRESHOLD {
            self.silent_seconds_total += self.window_seconds;
        }
        self.window_seconds = 0.0;
        self.last_level = 0.0;
        lvl
    }

    /// 累计音频秒数（心跳事件 audio_seconds 字段）
    pub fn audio_seconds(&self) -> f64 {
        self.audio_seconds_total
    }

    /// 累计静音秒数（诊断："有声但无字幕"排查）
    pub fn silent_seconds(&self) -> f64 {
        self.silent_seconds_total
    }

    /// 最近窗口是否静音
    pub fn is_silent(&self) -> bool {
        self.current_level() < SILENCE_RMS_THRESHOLD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    #[test]
    fn silence_after_speech_does_not_retain_previous_level() {
        let mut d = LevelDetector::new();
        assert_eq!(d.push(&[0.5; RATE], RATE), Some(0.5));
        d.last_emit = Some(Instant::now() - LEVEL_EMIT_INTERVAL);
        assert_eq!(d.push(&[0.0; RATE / 10], RATE), Some(0.0));
        assert!(d.is_silent());
        assert!((d.silent_seconds() - 0.1).abs() < 1e-6);
    }

    #[test]
    fn silence_yields_zero() {
        let mut d = LevelDetector::new();
        let lvl = d.push(&[0.0; RATE / 20], RATE);
        assert_eq!(lvl, Some(0.0));
        assert!(d.is_silent());
    }

    #[test]
    fn loud_signal_yields_positive() {
        let mut d = LevelDetector::new();
        // 0.5 幅度正弦 → RMS ≈ 0.354
        let chunk: Vec<f32> = (0..RATE / 10)
            .map(|k| (k as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin() * 0.5)
            .collect();
        let lvl = d.push(&chunk, RATE).unwrap();
        assert!((lvl - 0.354).abs() < 0.03, "lvl={lvl}");
    }

    #[test]
    fn clamps_above_one() {
        let mut d = LevelDetector::new();
        d.push(&[2.0; 100], RATE);
        assert_eq!(d.take_level(), 1.0);
    }

    #[test]
    fn throttles_to_interval() {
        let mut d = LevelDetector::new();
        // 第一块立即产出
        assert!(d.push(&[0.1; 160], RATE).is_some());
        // 节流窗口内的后续块不产出
        assert!(d.push(&[0.1; 160], RATE).is_none());
    }

    #[test]
    fn take_resets_window() {
        let mut d = LevelDetector::new();
        d.push(&[0.5; 1000], RATE);
        assert!(d.take_level() > 0.0);
        assert_eq!(d.take_level(), 0.0); // 窗口已重置
    }

    #[test]
    fn audio_seconds_accumulates() {
        let mut d = LevelDetector::new();
        d.push(&[0.1; RATE], RATE);
        assert!((d.audio_seconds() - 1.0).abs() < 1e-6);
    }
}
