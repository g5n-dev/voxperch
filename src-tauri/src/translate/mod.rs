//! 翻译层（T03）：Translator trait + 引擎档位路由（v0.3）。
//!
//! 档位：apple（默认，macOS 本机翻译）/ embedded（llama.cpp 进程内）/ ollama（增强档）/
//! cloud（P2 显式开关，T05 遗留补全：HTTPS-only、仅发文本、运行时门控）/
//! off（ASR-only 短路，模型不加载内存归零）。档位切换 = 销毁旧引擎 + 按需构建新引擎（≤10s）。

pub mod apple;
pub mod cloud;
pub mod embedded;
pub mod ollama;

use thiserror::Error;

/// 翻译错误（thiserror 分层 → error 事件 {code, userHint, detail}）
#[derive(Debug, Error)]
pub enum TranslateError {
    #[error("系统翻译不可用: {0}")]
    AppleUnavailable(String),
    /// 内置引擎初始化失败（模型缺失/加载超时等）
    #[error("内置翻译引擎初始化失败: {0}")]
    EmbeddedInit(String),
    /// 推理失败（tokenize/decode/空输出等）
    #[error("翻译推理失败: {0}")]
    Inference(String),
    /// Ollama 增强档不可用（未运行/模型未拉取/请求失败）
    #[error("Ollama 不可用: {0}")]
    OllamaUnavailable(String),
    /// 云翻译不可用（P2 档：未配置/网络失败/响应解析失败）
    #[error("云翻译不可用: {0}")]
    CloudUnavailable(String),
    /// 队列已满背压丢弃（D4：标记"未译"，非致命）
    #[error("翻译队列已满，跳过本句")]
    QueueOverflow,
    /// 翻译被取消（管道停止/引擎切换）
    #[error("翻译已取消")]
    Cancelled,
    /// 单句超时（D6 降级入口）
    #[error("翻译超时")]
    Timeout,
}

impl TranslateError {
    /// 分层错误码（error 事件 code 字段）
    pub fn code(&self) -> &'static str {
        match self {
            Self::AppleUnavailable(_) => "translate-apple-unavailable",
            Self::EmbeddedInit(_) => "translate-embedded-init",
            Self::Inference(_) => "translate-inference",
            Self::OllamaUnavailable(_) => "translate-ollama-unavailable",
            Self::CloudUnavailable(_) => "translate-cloud-unavailable",
            Self::QueueOverflow => "translate-queue-overflow",
            Self::Cancelled => "translate-cancelled",
            Self::Timeout => "translate-timeout",
        }
    }

    /// 用户可操作话术（error 事件 userHint 字段）
    pub fn user_hint(&self) -> String {
        match self {
            Self::AppleUnavailable(d) => d.clone(),
            Self::EmbeddedInit(_) => "内置翻译模型加载失败，已切换为仅显示原文".into(),
            Self::Inference(_) => "本句翻译失败，仅显示原文".into(),
            Self::OllamaUnavailable(d) => format!("Ollama 增强档不可用：{d}"),
            Self::CloudUnavailable(d) => format!("云翻译失败：{d}，已仅显示原文"),
            Self::QueueOverflow => "翻译排队已满，本句仅显示原文".into(),
            Self::Cancelled => "翻译已取消".into(),
            Self::Timeout => "翻译超时，本句仅显示原文".into(),
        }
    }
}

/// 单句翻译请求（final 定稿文本 + 源/目标语言）。
/// source_lang 由链路确定性信息（ASR locale）派生，取代模型对方向的猜测——
/// Iteration #4 P1「ZH→EN 偶发原样输出」根因修复
#[derive(Debug, Clone)]
pub struct TranslationRequest {
    /// 关联字幕行 ULID（回填事件用）
    pub line_id: String,
    /// 原文
    pub text: String,
    /// 源语言简码（zh/en/ja；ASR locale 主语言子 tag）
    pub source_lang: String,
    /// 目标语言简码（zh/en/ja）
    pub target_lang: String,
}

impl TranslationRequest {
    /// 源 = 目标（同语言无需翻译；调用方确定性短路，不进引擎）
    pub fn same_language(&self) -> bool {
        self.source_lang == self.target_lang
    }
}

/// 从 ASR locale 派生源语言简码。
/// 支持两种编码：BCP 47（`zh-CN` → `zh`）与 whisper 复合（`/path/model.gguf::zh` → `zh`）
pub fn derive_source_lang(locale: &str) -> String {
    locale
        .rsplit("::")
        .next()
        .unwrap_or(locale)
        .split('-')
        .next()
        .unwrap_or("en")
        .to_string()
}

/// 翻译器统一接口
pub trait Translator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError>;
    fn name(&self) -> &'static str;
}

/// 引擎档位（与前端 TranslateEngine 设置对齐）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// ASR-only（关闭翻译，模型不加载）
    Off,
    /// Apple Translation（默认）
    Apple,
    /// 内置 llama.cpp 1.5b
    Embedded,
    /// Ollama qwen2.5:3b（增强档，探测到已运行才可切）
    Ollama,
    /// 云翻译（P2 显式开关：默认关闭 + 二次确认 + 仅发文本；HTTPS-only）
    Cloud,
}

impl EngineKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "apple" => Some(Self::Apple),
            "embedded" => Some(Self::Embedded),
            "ollama" => Some(Self::Ollama),
            "cloud" => Some(Self::Cloud),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Apple => "apple",
            Self::Embedded => "embedded",
            Self::Ollama => "ollama",
            Self::Cloud => "cloud",
        }
    }

    /// 单句翻译超时。Apple 跨进程调用和云档的网络请求各有独立的超时。
    pub fn timeout(&self) -> std::time::Duration {
        match self {
            Self::Apple => std::time::Duration::from_secs(6),
            Self::Cloud => std::time::Duration::from_millis(5500),
            _ => crate::pipeline::backpressure::TRANSLATE_TIMEOUT,
        }
    }
}

/// 测试支持：哑翻译器（echo 原文 + 可配延迟；背压/队列/超时单测用）
#[cfg(test)]
pub mod tests_support {
    use super::*;
    use std::sync::Arc;

    pub struct EchoTranslator {
        pub calls: Arc<std::sync::atomic::AtomicUsize>,
        pub delay: std::time::Duration,
    }

    impl Translator for EchoTranslator {
        fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(self.delay);
            Ok(format!("[zh] {}", req.text))
        }
        fn name(&self) -> &'static str {
            "echo"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_kind_roundtrip() {
        for k in [
            EngineKind::Off,
            EngineKind::Apple,
            EngineKind::Embedded,
            EngineKind::Ollama,
            EngineKind::Cloud,
        ] {
            assert_eq!(EngineKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(EngineKind::parse("bogus"), None);
    }

    #[test]
    fn error_codes_and_hints() {
        let e = TranslateError::Timeout;
        assert_eq!(e.code(), "translate-timeout");
        assert!(e.user_hint().contains("超时"));
        let e = TranslateError::QueueOverflow;
        assert_eq!(e.code(), "translate-queue-overflow");
        let e = TranslateError::CloudUnavailable("401".into());
        assert_eq!(e.code(), "translate-cloud-unavailable");
        assert!(e.user_hint().contains("云翻译失败"));
    }
}
