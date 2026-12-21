//! 音频捕获层：AudioSource trait + 源工厂（架构 3. 文件列表）。
//!
//! 所有源收敛到统一输出格式：**PCM f32 / 16kHz / mono**（工程约定）。
//! 系统声音使用 Core Audio Process Tap，首次需要系统音频录制许可。
//! 仅显式选择麦克风时才会启动麦克风输入。

mod io;
pub mod mic;
pub mod resample;
pub mod sck;
pub mod tap;

use std::sync::mpsc;

use thiserror::Error;

/// 捕获源类型（与前端 AudioSourceKind 对齐）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// 系统声卡输出（Process Tap）
    System,
    /// 麦克风输入
    Mic,
}

/// 统一输出帧：f32 / 16kHz / mono
pub const TARGET_RATE: usize = 16_000;

/// 捕获层错误（thiserror 分层 → error 事件 {code, userHint, detail}）
#[derive(Debug, Error)]
pub enum AudioError {
    /// Process Tap 创建失败（R1 风险面：API 不可用/权限异常）
    #[error("创建系统音频 Tap 失败: {0}")]
    TapCreate(String),
    /// aggregate device 组装失败
    #[error("组装聚合设备失败: {0}")]
    AggregateCreate(String),
    /// 设备 IO 启动失败
    #[error("启动音频设备失败: {0}")]
    DeviceStart(String),
    /// 麦克风权限错误，区分用户拒绝、系统限制和等待超时。
    #[error("{0}")]
    MicAccess(String),
    /// 无可用输入设备（麦克风场景）
    #[error("未找到可用的输入设备")]
    NoInputDevice,
    /// 管道已停止（消费者侧正常关闭；T02.5 ASR 桥消费侧使用）
    #[error("音频管道已停止")]
    Stopped,
}

impl AudioError {
    /// 错误码（前端 toast 与诊断用）
    pub fn code(&self) -> &'static str {
        match self {
            AudioError::TapCreate(_) => "audio-tap-create-failed",
            AudioError::AggregateCreate(_) => "audio-aggregate-create-failed",
            AudioError::DeviceStart(_) => "audio-device-start-failed",
            AudioError::MicAccess(_) => "mic-access",
            AudioError::NoInputDevice => "audio-no-input-device",
            AudioError::Stopped => "audio-stopped",
        }
    }

    /// 可操作话术（前端 toast 直显）
    pub fn user_hint(&self) -> String {
        match self {
            AudioError::TapCreate(_) | AudioError::AggregateCreate(_) => {
                "系统音频捕获失败，请在系统设置的「隐私与安全性」中检查系统音频录制权限后重试"
                    .into()
            }
            AudioError::DeviceStart(_) => "音频设备启动失败，请检查系统声音输出设备".into(),
            AudioError::MicAccess(hint) => hint.clone(),
            AudioError::NoInputDevice => "未检测到麦克风，请连接麦克风后重试".into(),
            AudioError::Stopped => "字幕捕获已停止".into(),
        }
    }
}

/// 捕获产物流：下游（T02.5 起为 ASR 桥）从 channel 消费 f32/16k/mono 帧
pub type SampleChunk = Vec<f32>;
pub type SampleReceiver = mpsc::Receiver<SampleChunk>;

/// 启动结果：捕获句柄 + 采样接收端（消费侧独占持有 Receiver）
pub struct Capture {
    /// 停止信号（true = 已请求停止；CaptureHandle Drop 自动置位）
    pub handle: CaptureHandle,
    /// f32/16k/mono 采样流接收端
    pub samples: SampleReceiver,
}

/// 捕获句柄：stop() 幂等，drop 即全链路清理
pub struct CaptureHandle {
    /// 停止信号（true = 已请求停止）
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 源实现侧的清理动作（stop 设备后调用；tap 的设备 Drop 在其线程内完成）
    teardown: Option<std::boxed::Box<dyn FnOnce() + Send>>,
}

impl CaptureHandle {
    pub(crate) fn new(
        stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
        teardown: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            stop_flag,
            teardown: Some(std::boxed::Box::new(teardown)),
        }
    }

    /// 请求停止（幂等）
    pub fn request_stop(&self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(t) = self.teardown.take() {
            t();
        }
    }
}

/// 捕获源 trait（架构：Tap → SCK → BlackHole 优先级收敛）
pub trait AudioSource: Send {
    /// 源类型
    fn kind(&self) -> SourceKind;
    /// 启动捕获，返回 f32/16k/mono 采样流
    fn start(&mut self) -> Result<Capture, AudioError>;
}

/// 源工厂：按类型构造捕获源
pub fn create_source(kind: SourceKind) -> std::boxed::Box<dyn AudioSource> {
    match kind {
        SourceKind::System => std::boxed::Box::new(tap::ProcessTapSource::new()),
        SourceKind::Mic => std::boxed::Box::new(mic::MicSource::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_stable() {
        // 前端按 code 分错误引导，防误改
        assert_eq!(
            AudioError::TapCreate("x".into()).code(),
            "audio-tap-create-failed"
        );
        assert_eq!(AudioError::NoInputDevice.code(), "audio-no-input-device");
        assert_eq!(AudioError::Stopped.code(), "audio-stopped");
    }

    #[test]
    fn error_hints_actionable() {
        let e = AudioError::AggregateCreate("boom".into());
        assert!(e.user_hint().contains("重试"));
    }

    #[test]
    fn factory_routes_by_kind() {
        assert_eq!(create_source(SourceKind::System).kind(), SourceKind::System);
        assert_eq!(create_source(SourceKind::Mic).kind(), SourceKind::Mic);
    }

    #[test]
    fn target_rate_is_16k() {
        assert_eq!(TARGET_RATE, 16_000);
    }
}
