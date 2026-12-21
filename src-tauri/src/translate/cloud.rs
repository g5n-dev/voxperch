//! 云翻译引擎（T05 P2 显式开关，v0.3 架构 1.4/工程约定隐私红线）。
//!
//! 红线约束：
//! - **默认关闭**：仅当用户显式切到 cloud 档才启用（前端二次确认，Rust 侧同样校验配置）
//! - **仅发文本**：请求体只有 final 定稿文本与目标语言指令，绝不含音频
//! - **HTTPS-only**：api_base 非 https:// 直接拒绝
//! - **key 不落盘、不进命令行**：API key 仅从环境变量读取
//!   （VOXPERCH_CLOUD_API_KEY 优先，回退 OPENAI_API_KEY）；
//!   curl 走 `-H @file`（0600 临时文件，Translator Drop 时删除），`ps` 看不到 key
//! - **零新增依赖**：curl 子进程（whisper_model.rs 同模式），OpenAI 兼容 chat/completions
//!
//! 超时：curl `--max-time 5s` 子进程级兜底；调度层 per-engine 超时（EngineKind::timeout）
//! 云档 5.5s，略宽于 curl 让其先自然退出。

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Deserialize;

use super::{TranslateError, TranslationRequest, Translator};

/// 默认端点（OpenAI 兼容；可换 DeepSeek/智谱等任意兼容 base）
pub const DEFAULT_API_BASE: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
/// curl 子进程级超时（调度层云档超时 5.5s，略宽让 curl 先退出）
const CURL_MAX_TIME_SECS: u64 = 5;

/// 云翻译配置（非敏感部分；可持久化）。API key 永远只从环境变量来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudConfig {
    /// OpenAI 兼容端点 base（必须 https://，结尾不带 /）
    pub api_base: String,
    /// 模型名（如 gpt-4o-mini / deepseek-chat）
    pub model: String,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            api_base: DEFAULT_API_BASE.into(),
            model: DEFAULT_MODEL.into(),
        }
    }
}

impl CloudConfig {
    /// 校验并规范化（trim 尾部 /；拒绝非 https）
    pub fn normalize(&self) -> Result<Self, TranslateError> {
        let base = self.api_base.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            return Err(TranslateError::CloudUnavailable("API base 为空".into()));
        }
        if !base.starts_with("https://") {
            return Err(TranslateError::CloudUnavailable(format!(
                "API base 必须为 https://（当前 {base}）——明文 http 会泄露字幕内容"
            )));
        }
        let model = self.model.trim().to_string();
        if model.is_empty() {
            return Err(TranslateError::CloudUnavailable("模型名为空".into()));
        }
        Ok(Self { api_base: base, model })
    }
}

/// 从环境变量读 API key（不落盘红线；全部为空 = 未配置）。
/// VOXPERCH_CLOUD_API_KEY 优先；兼容旧名 LIVE_SUBTITLES_CLOUD_API_KEY（更名过渡）；
/// 最后回退 OPENAI_API_KEY。
pub fn api_key_from_env() -> Option<String> {
    std::env::var("VOXPERCH_CLOUD_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("LIVE_SUBTITLES_CLOUD_API_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| {
            std::env::var("OPENAI_API_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// 构造翻译请求体（仅文本外发；system 指令 + 用户原文，temperature 0.1）。
/// 方向显式化（P1 修复）：from src into dst 由链路 locale 确定性给出
fn build_request_body(cfg: &CloudConfig, req: &TranslationRequest) -> String {
    let src = super::embedded::lang_name(&req.source_lang);
    let dst = super::embedded::lang_name(&req.target_lang);
    serde_json::json!({
        "model": cfg.model,
        "temperature": 0.1,
        "messages": [
            {
                "role": "system",
                "content": format!(
                    "You are a subtitle translator. Translate the user's text from {src} into {dst}. \
                     Output ONLY the {dst} translation in one line, no explanations, no quotes."
                )
            },
            { "role": "user", "content": req.text }
        ]
    })
    .to_string()
}

/// 解析 OpenAI 兼容 chat/completions 响应（纯函数，单测覆盖）
fn parse_response(body: &str) -> Result<String, TranslateError> {
    #[derive(Deserialize)]
    struct ChatResponse {
        choices: Vec<Choice>,
    }
    #[derive(Deserialize)]
    struct Choice {
        message: Message,
    }
    #[derive(Deserialize)]
    struct Message {
        content: Option<String>,
    }
    let parsed: ChatResponse = serde_json::from_str(body)
        .map_err(|e| TranslateError::CloudUnavailable(format!("响应解析失败: {e}")))?;
    let text = parsed
        .choices
        .first()
        .and_then(|c| c.message.content.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TranslateError::CloudUnavailable("响应为空".into()))?;
    Ok(text.to_string())
}

/// 写 0600 权限的 Authorization header 文件（curl -H @file 消费；Drop 删除）
fn write_key_header_file(key: &str) -> Result<PathBuf, TranslateError> {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "voxperch-cloud-key-{}",
        ulid::Ulid::new()
    ));
    fs::write(&path, format!("Authorization: Bearer {key}\n"))
        .and_then(|_| {
            // 最佳努力收紧权限（temp dir 本身 0700；显式 0600 防同用户其他进程误读）
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            }
            #[cfg(not(unix))]
            Ok(())
        })
        .map_err(|e| TranslateError::CloudUnavailable(format!("key 临时文件写入失败: {e}")))?;
    Ok(path)
}

/// 云翻译引擎。new() 时写 key header 临时文件；Drop 删除（引擎线程退出即清理）。
pub struct CloudTranslator {
    cfg: CloudConfig,
    key_file: PathBuf,
}

impl CloudTranslator {
    /// 构建（配置校验 + key 就绪检查 + header 文件落盘）
    pub fn new(cfg: &CloudConfig) -> Result<Self, TranslateError> {
        let cfg = cfg.normalize()?;
        let key = api_key_from_env().ok_or_else(|| {
            TranslateError::CloudUnavailable(
                "未配置 API key（环境变量 VOXPERCH_CLOUD_API_KEY 或 OPENAI_API_KEY）".into(),
            )
        })?;
        let key_file = write_key_header_file(&key)?;
        Ok(Self { cfg, key_file })
    }
}

impl Translator for CloudTranslator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
        // 同语言确定性短路（零外发红线优先：不必要文本绝不出网）
        if req.same_language() {
            return Ok(req.text.trim().to_string());
        }
        let url = format!("{}/chat/completions", self.cfg.api_base);
        let body = build_request_body(&self.cfg, req);
        // body 经 stdin（--data-binary @-）：文本任意字符安全，不进命令行不落盘
        let mut child = Command::new("curl")
            .arg("-sS")
            .arg("--fail")
            .arg("--max-time")
            .arg(CURL_MAX_TIME_SECS.to_string())
            .arg("-X")
            .arg("POST")
            .arg("-H")
            .arg("Content-Type: application/json")
            .arg("-H")
            .arg(format!("@{}", self.key_file.display()))
            .arg("--data-binary")
            .arg("@-")
            .arg(&url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| TranslateError::CloudUnavailable(format!("curl 启动失败: {e}")))?;
        {
            let stdin = child
                .stdin
                .as_mut()
                .ok_or_else(|| TranslateError::CloudUnavailable("stdin 不可用".into()))?;
            stdin
                .write_all(body.as_bytes())
                .map_err(|e| TranslateError::CloudUnavailable(format!("请求体写入失败: {e}")))?;
            // drop stdin handle → curl 收到 EOF 开始请求
        }
        let out = child
            .wait_with_output()
            .map_err(|e| TranslateError::CloudUnavailable(format!("curl 执行失败: {e}")))?;
        if !out.status.success() {
            // --fail 时 4xx/5xx 退出码 22；stderr 带状态码行
            let stderr = String::from_utf8_lossy(&out.stderr);
            let detail = stderr.lines().last().unwrap_or_default().trim();
            return Err(TranslateError::CloudUnavailable(format!(
                "HTTP 失败（{}）{detail}",
                out.status.code().unwrap_or(-1)
            )));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_response(&stdout)
    }

    fn name(&self) -> &'static str {
        "cloud"
    }
}

impl Drop for CloudTranslator {
    fn drop(&mut self) {
        // key 临时文件清理（引擎线程退出 = 云档关闭/切换，不留痕）
        let _ = fs::remove_file(&self.key_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn req(text: &str) -> TranslationRequest {
        TranslationRequest {
            line_id: "test".into(),
            text: text.into(),
            source_lang: "en".into(),
            target_lang: "zh".into(),
        }
    }

    #[test]
    fn config_rejects_http_and_empty() {
        let http = CloudConfig {
            api_base: "http://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
        };
        assert!(http.normalize().is_err(), "明文 http 必须拒绝");

        let empty_model = CloudConfig {
            api_base: DEFAULT_API_BASE.into(),
            model: "  ".into(),
        };
        assert!(empty_model.normalize().is_err());

        let trailing = CloudConfig {
            api_base: "https://api.openai.com/v1/".into(),
            model: " gpt-4o-mini ".into(),
        };
        let n = trailing.normalize().expect("合法配置应通过");
        assert_eq!(n.api_base, "https://api.openai.com/v1");
        assert_eq!(n.model, "gpt-4o-mini");
    }

    #[test]
    fn request_body_contains_text_and_lang_only() {
        // 仅发文本红线：请求体不应携带行 ID 等元数据
        let cfg = CloudConfig::default();
        let body = build_request_body(&cfg, &req("Hello world"));
        assert!(body.contains("Hello world"));
        assert!(body.contains("Simplified Chinese"));
        assert!(!body.contains("test"), "不应外发行 ID");
    }

    #[test]
    fn parse_response_extracts_content() {
        let ok = r#"{"choices":[{"message":{"content":" 你好世界 \n"}}]}"#;
        assert_eq!(parse_response(ok).unwrap(), "你好世界");

        let empty = r#"{"choices":[]}"#;
        assert!(parse_response(empty).is_err());
        let garbage = "not json";
        assert!(parse_response(garbage).is_err());
        let blank = r#"{"choices":[{"message":{"content":"  "}}]}"#;
        assert!(parse_response(blank).is_err(), "空白输出视为失败");
    }

    #[test]
    fn key_header_file_roundtrip_and_cleanup() {
        // 仅验证文件读写与清理机制；key 值为测试占位
        let path = write_key_header_file("sk-test-placeholder").expect("temp file");
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.starts_with("Authorization: Bearer sk-test-placeholder"));
        assert!(path.exists());
        let _ = fs::remove_file(&path);
        assert!(!path.exists());
    }

    #[test]
    fn translator_new_without_key_is_configured_error() {
        // 预期错误要么是 key 缺失（环境无 key），要么 key 文件写入成功（有 key）——
        // 两种都合法；本机若恰好配置了 OPENAI_API_KEY 则验证成功路径可构造并 Drop 清理
        if let Ok(t) = CloudTranslator::new(&CloudConfig::default()) {
            let key_file = t.key_file.clone();
            drop(t);
            assert!(!key_file.exists(), "Drop 应删除 key 临时文件");
        }
    }

    #[test]
    fn engine_kind_cloud_timeout_wider_than_curl() {
        // 调度层云档超时应宽于 curl 自身 max-time（让 curl 先自然退出占优）
        use super::super::EngineKind;
        assert!(EngineKind::Cloud.timeout() > Duration::from_secs(CURL_MAX_TIME_SECS));
        // 本地档维持既有 2.5s
        assert_eq!(EngineKind::Embedded.timeout(), Duration::from_millis(2500));
    }
}
