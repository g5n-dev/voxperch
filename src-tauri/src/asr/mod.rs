//! ASR 层（T02.5）：识别模式枚举 + AsrSink trait + 系统 Speech 引擎。
//! T04 起 whisper 高精度档（whisper-rs Metal + VAD 分段 + 模型下载管理）。
//!
//! 工程约定（架构“ASR 层约定”）：partial 事件不上屏以外的任何副作用（不写库、
//! 不送翻译）；只有 final 触发入库与翻译，避免半成品污染历史与译文。

pub mod service;
pub mod system;
pub mod whisper;
pub mod whisper_model;

use thiserror::Error;

/// 识别模式（架构 1.3 档位；whisper 为 M2）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrMode {
    /// 系统自动：系统 Speech，本机识别优先（requiresOnDeviceRecognition=true）
    SystemAuto,
    /// 仅本机 + 语言校验（不可用语言置灰）
    SystemOnDevice,
    /// whisper 高精度档（M2，占位）
    Whisper,
    Service,
}

impl AsrMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            AsrMode::SystemAuto => "system-auto",
            AsrMode::SystemOnDevice => "system-ondevice",
            AsrMode::Whisper => "whisper",
            AsrMode::Service => "service",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "system-auto" => Some(AsrMode::SystemAuto),
            "system-ondevice" => Some(AsrMode::SystemOnDevice),
            "whisper" => Some(AsrMode::Whisper),
            "service" => Some(AsrMode::Service),
            _ => None,
        }
    }
}

/// ASR 层错误（thiserror 分层 → error 事件 {code,userHint,detail}）
#[derive(Debug, Error)]
pub enum AsrError {
    /// TCC 授权被拒绝/受限（专属错误码，引导直达系统设置）
    #[error("语音识别权限不可用（状态 {0}）")]
    NotAuthorized(i32),
    /// 语言不受支持（SFSpeechRecognizer(locale:) == nil）
    #[error("识别语言不受系统支持: {0}")]
    UnsupportedLocale(String),
    /// onDeviceOnly 但语言不支持本机识别
    #[error("语言 {0} 不支持本机识别（需下载语言资产或切 whisper 档）")]
    NotOnDevice(String),
    #[error("本机语音识别未能启动")]
    SessionStartFailed,
    /// 识别会话运行期错误（Speech 框架回调 error）
    #[error("识别会话错误: {0}")]
    SessionFailed(String),
    /// FFI 层返回未知错误码
    #[error("ASR 桥内部错误（code={0}）")]
    UnknownCode(i32),
    /// 音频/识别管道已停止（正常关闭路径）
    #[error("识别已停止")]
    Stopped,
    /// whisper 引擎初始化失败（模型缺失/损坏/GPU 不可用）
    #[error("whisper 引擎初始化失败: {0}")]
    WhisperInit(String),
    /// whisper 转录运行期错误
    #[error("whisper 转录失败: {0}")]
    WhisperSession(String),
    #[error("音频转写服务错误: {0}")]
    AudioService(&'static str),
}

impl AsrError {
    /// 错误码（前端按 code 分错误引导；与 swift LsAsrError 对齐）
    pub fn code(&self) -> &'static str {
        match self {
            AsrError::NotAuthorized(_) => "speech-permission-denied",
            AsrError::UnsupportedLocale(_) => "asr-unsupported-locale",
            AsrError::NotOnDevice(_) => "asr-locale-not-ondevice",
            AsrError::SessionStartFailed => "asr-start-failed",
            AsrError::SessionFailed(_) => "asr-session-failed",
            AsrError::UnknownCode(_) => "asr-unknown",
            AsrError::Stopped => "asr-stopped",
            AsrError::WhisperInit(_) => "whisper-init-failed",
            AsrError::WhisperSession(_) => "whisper-transcribe-failed",
            AsrError::AudioService(_) => "audio-service-failed",
        }
    }

    /// 可操作话术（前端 toast 直显）
    pub fn user_hint(&self) -> String {
        match self {
            AsrError::NotAuthorized(_) => {
                "请到 系统设置 → 隐私与安全性 → 语音识别 开启 VoxPerch 权限后重试".into()
            }
            AsrError::UnsupportedLocale(l) => {
                format!("系统语音识别不支持 {l}，请在设置页切换识别语言")
            }
            AsrError::NotOnDevice(l) => format!(
                "{l} 暂不支持本机识别：可在 系统设置 → 键盘 → 听写 中下载语言资产，或切换 whisper 高精度档"
            ),
            AsrError::SessionStartFailed => "本机语音识别未能启动，请确认识别语言已安装，或切换语言后重试。".into(),
            AsrError::SessionFailed(_) => "识别会话异常，正在自动恢复…（多次出现请重启应用）".into(),
            AsrError::UnknownCode(_) => "识别内部错误，请重试或重启应用".into(),
            AsrError::Stopped => "字幕识别已停止".into(),
            AsrError::WhisperInit(d) => {
                format!("whisper 高精度档启动失败：{d}（请确认模型已下载完整）")
            }
            AsrError::WhisperSession(_) => "whisper 转译失败，本段已跳过".into(),
            AsrError::AudioService(reason) => (*reason).into(),
        }
    }
}

/// ASR 产出汇（pipeline 转发到事件层 + T03 翻译队列 + 历史 DB）。
/// Send+Sync：Speech 框架回调线程与管道线程都可能触达
pub trait AsrSink: Send + Sync {
    /// partial 实时文本（只刷新当前行渲染区；不入库不送翻译）
    fn partial(&self, text: &str);
    /// final 定稿文本（入库 + 送翻译；ULID 由 pipeline 生成关联译文）
    fn final_result(&self, text: &str);
    /// ASR 层错误（error 事件）
    fn asr_error(&self, err: &AsrError);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asr_mode_roundtrip() {
        for m in [AsrMode::SystemAuto, AsrMode::SystemOnDevice, AsrMode::Whisper] {
            assert_eq!(AsrMode::parse(m.as_str()), Some(m));
        }
        assert_eq!(AsrMode::parse("bogus"), None);
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(
            AsrError::NotAuthorized(1).code(),
            "speech-permission-denied"
        );
        assert_eq!(
            AsrError::NotOnDevice("en-US".into()).code(),
            "asr-locale-not-ondevice"
        );
        assert_eq!(AsrError::SessionFailed("x".into()).code(), "asr-session-failed");
    }

    #[test]
    fn hints_actionable() {
        assert!(AsrError::NotAuthorized(1).user_hint().contains("系统设置"));
        assert!(AsrError::NotOnDevice("ja-JP".into()).user_hint().contains("听写"));
    }
}
