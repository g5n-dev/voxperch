//! ScreenCaptureKit 兜底捕获（架构 1.2：兜底 1，覆盖 macOS 13.x / tap 失败场景）。
//!
//! T02 定位：**可编译开关**（验收项：SCK 兜底路径可编译开关启用）。
//! 实际实现依赖 swift 桥接层 `swift/ScreenAudioBridge.swift`（T02.5 与
//! SpeechAsrBridge 一起接入 build.rs swift 编译管线）。
//! 在桥接层就绪前，本模块提供编译门控的占位实现：
//! - feature `sck-fallback` 关闭（默认）：模块编译为占位，start 返回明确错误
//! - feature `sck-fallback` 开启：编译 SCK 桥接调用路径（T02.5 后补全）

use super::{AudioError, AudioSource, Capture, SourceKind};

/// SCK 兜底源（占位：桥接层 T02.5 接入后补全实现）
pub struct SckSource {
    _private: (),
}

impl SckSource {
    pub fn new() -> Self {
        Self { _private: () }
    }
}

impl Default for SckSource {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for SckSource {
    fn kind(&self) -> SourceKind {
        SourceKind::System
    }

    fn start(&mut self) -> Result<Capture, AudioError> {
        // T02 阶段：tap 主链路已验证可用，SCK 未接入桥接层前明确报错
        // （而非静默失败——工程约定：禁止静默失败）
        Err(AudioError::TapCreate(
            "SCK 兜底路径未启用（需 swift 桥接层，T02.5 接入）".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sck_placeholder_returns_actionable_error() {
        let mut s = SckSource::new();
        // Capture 非 Debug，走 match 断言（不用 unwrap_err）
        let err = match s.start() {
            Ok(_) => panic!("SCK 占位不应启动成功"),
            Err(e) => e,
        };
        // 明确错误码 + 可操作话术（不静默）
        assert_eq!(err.code(), "audio-tap-create-failed");
        assert!(err.user_hint().contains("重试"));
    }
}
