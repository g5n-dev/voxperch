//! 翻译层（T03）：Translator trait + 引擎档位路由（v0.3）。
//!
//! 档位：embedded（默认，llama.cpp 进程内）/ ollama（增强档，探测到已运行才可切）/
//! off（ASR-only 短路，模型不加载内存归零）。档位切换 = 销毁旧引擎 + 按需构建新引擎（≤10s）。

pub mod embedded;
pub mod ollama;

use thiserror::Error;

/// 翻译错误（thiserror 分层 → error 事件 {code, userHint, detail}）
#[derive(Debug, Error)]
pub enum TranslateError {
    /// 内置引擎初始化失败（模型缺失/加载超时等）
    #[error("内置翻译引擎初始化失败: {0}")]
    EmbeddedInit(String),
    /// 推理失败（tokenize/decode/空输出等）
    #[error("翻译推理失败: {0}")]
    Inference(String),
    /// Ollama 增强档不可用（未运行/模型未拉取/请求失败）
    #[error("Ollama 不可用: {0}")]
    OllamaUnavailable(String),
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
            Self::EmbeddedInit(_) => "translate-embedded-init",
            Self::Inference(_) => "translate-inference",
            Self::OllamaUnavailable(_) => "translate-ollama-unavailable",
            Self::QueueOverflow => "translate-queue-overflow",
            Self::Cancelled => "translate-cancelled",
            Self::Timeout => "translate-timeout",
        }
    }

    /// 用户可操作话术（error 事件 userHint 字段）
    pub fn user_hint(&self) -> String {
        match self {
            Self::EmbeddedInit(_) => "内置翻译模型加载失败，已切换为仅显示原文".into(),
            Self::Inference(_) => "本句翻译失败，仅显示原文".into(),
            Self::OllamaUnavailable(d) => format!("Ollama 增强档不可用：{d}"),
            Self::QueueOverflow => "翻译排队已满，本句仅显示原文".into(),
            Self::Cancelled => "翻译已取消".into(),
            Self::Timeout => "翻译超时，本句仅显示原文".into(),
        }
    }
}

/// 单句翻译请求（final 定稿文本 + 目标语言）
#[derive(Debug, Clone)]
pub struct TranslationRequest {
    /// 关联字幕行 ULID（回填事件用）
    pub line_id: String,
    /// 原文
    pub text: String,
    /// 目标语言简码（zh/en/ja）
    pub target_lang: String,
}

/// 翻译器统一接口（embedded/ollama 同构；cloud 为 P2 占位）
pub trait Translator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError>;
    fn name(&self) -> &'static str;
}

/// 引擎档位（与前端 TranslateEngine 设置对齐）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// ASR-only（关闭翻译，模型不加载）
    Off,
    /// 内置 llama.cpp 1.5b（默认）
    Embedded,
    /// Ollama qwen2.5:3b（增强档，探测到已运行才可切）
    Ollama,
}

impl EngineKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "embedded" => Some(Self::Embedded),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Embedded => "embedded",
            Self::Ollama => "ollama",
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
        for k in [EngineKind::Off, EngineKind::Embedded, EngineKind::Ollama] {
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
    }
}
