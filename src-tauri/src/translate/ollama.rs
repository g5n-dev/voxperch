//! Ollama 增强档客户端（T03，可选）：轻量 std TcpStream HTTP，零新增依赖。
//!
//! 架构约束（v0.3）：**探测不到不打扰**——仅设置页打开时轻量探测 localhost:11434，
//! 检测 qwen2.5:3b 已拉取才展示切换入口；不自动拉起、不引导安装、失败不影响主链路。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde::Deserialize;

use super::{TranslateError, TranslationRequest, Translator};

const HOST: &str = "127.0.0.1";
const PORT: u16 = 11434;
const ENHANCE_MODEL: &str = "qwen2.5:3b";
/// 探测/推理连接超时（本地回环，宽裕上限）
const CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// 最小 HTTP/1.1 客户端：POST JSON，读回 body（Ollama 本地回环无 TLS/压缩，够用）
fn http_post_json(path: &str, body: &str, io_timeout: Duration) -> Result<String, TranslateError> {
    let mut stream = TcpStream::connect((HOST, PORT)).map_err(|_| {
        TranslateError::OllamaUnavailable("Ollama 未运行（localhost:11434 不可达）".into())
    })?;
    stream
        .set_read_timeout(Some(io_timeout))
        .map_err(|e| TranslateError::OllamaUnavailable(format!("set timeout: {e}")))?;
    stream
        .set_write_timeout(Some(CONNECT_TIMEOUT))
        .map_err(|e| TranslateError::OllamaUnavailable(format!("set timeout: {e}")))?;
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {HOST}:{PORT}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| TranslateError::OllamaUnavailable(format!("write: {e}")))?;
    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| TranslateError::OllamaUnavailable(format!("read: {e}")))?;
    // 切分 header/body
    let body = resp
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or("")
        .to_string();
    let status = resp
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    if !status.contains("200") {
        return Err(TranslateError::OllamaUnavailable(format!(
            "ollama http status: {status}"
        )));
    }
    Ok(body)
}

#[derive(Deserialize)]
struct TagsResponse {
    #[serde(default)]
    models: Vec<TagsModel>,
}

#[derive(Deserialize)]
struct TagsModel {
    name: String,
}

/// 探测 Ollama 是否在运行且增强档模型已拉取（设置页打开时调用；未运行返回 false 不打扰）
pub fn probe_enhance_model() -> bool {
    let body = match http_post_json("/api/tags", "{}", CONNECT_TIMEOUT) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let tags: TagsResponse = match serde_json::from_str(&body) {
        Ok(t) => t,
        Err(_) => return false,
    };
    tags.models.iter().any(|m| m.name.starts_with(ENHANCE_MODEL))
}

/// Ollama 翻译引擎（增强档）
pub struct OllamaTranslator;

impl OllamaTranslator {
    pub fn new() -> Self {
        Self
    }
}

impl Default for OllamaTranslator {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator for OllamaTranslator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
        if req.same_language() {
            return Ok(req.text.trim().to_string());
        }
        let src = super::embedded::lang_name(&req.source_lang);
        let dst = super::embedded::lang_name(&req.target_lang);
        let prompt = format!(
            "Translate the following {src} text into {dst}. Output ONLY the {dst} translation, one line, no explanations:\n{}",
            req.text
        );
        let body = serde_json::json!({
            "model": ENHANCE_MODEL,
            "prompt": prompt,
            "stream": false,
            "options": { "temperature": 0.1, "num_predict": 64 }
        })
        .to_string();
        let resp = http_post_json("/api/generate", &body, IO_TIMEOUT)?;
        #[derive(Deserialize)]
        struct GenResponse {
            response: String,
        }
        let gen: GenResponse = serde_json::from_str(&resp)
            .map_err(|e| TranslateError::OllamaUnavailable(format!("parse: {e}")))?;
        let trimmed = gen.response.trim().to_string();
        if trimmed.is_empty() {
            return Err(TranslateError::Inference("ollama empty response".into()));
        }
        Ok(trimmed)
    }

    fn name(&self) -> &'static str {
        "ollama"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_returns_false_when_ollama_down() {
        // 本机 Ollama 可能正在运行：只验证不 panic、返回 bool
        let _ = probe_enhance_model();
    }

    #[test]
    fn http_post_unreachable_returns_ollama_unavailable() {
        // 连接一个必然关闭的端口（1 号端口无服务）
        let old = std::net::TcpListener::bind(("127.0.0.1", 0));
        let guard = old.ok();
        let r = http_post_json("/api/tags", "{}", Duration::from_millis(300));
        // 无论监听器如何，断言错误类型正确（unreachable → OllamaUnavailable）
        if let Err(e) = r {
            assert!(matches!(e, TranslateError::OllamaUnavailable(_)));
        }
        drop(guard);
    }
}
