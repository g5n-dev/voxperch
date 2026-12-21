//! Local Ollama inference. Listing and switching models never starts a service or pulls a model.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde::Deserialize;

use super::{TranslateError, TranslationRequest, Translator};

pub const DEFAULT_MODEL: &str = "qwen2.5:3b";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPLY: usize = 8 * 1024 * 1024;

fn endpoint() -> SocketAddr {
    ([127, 0, 0, 1], 11434).into()
}

fn unavailable(hint: &str) -> TranslateError {
    TranslateError::OllamaUnavailable(hint.into())
}

fn malformed() -> TranslateError {
    unavailable("本机 Ollama 返回的数据不完整，请刷新重试。")
}

// Go's HTTP server may switch to chunked framing for larger model inventories.
// Decode framing before UTF-8 because a chunk boundary may split a character.
fn response_body(mut bytes: &[u8]) -> Result<Vec<u8>, TranslateError> {
    let split = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(malformed)?;
    let headers = std::str::from_utf8(&bytes[..split]).map_err(|_| malformed())?;
    let mut lines = headers.lines();
    if lines.next().and_then(|s| s.split_whitespace().nth(1)) != Some("200") {
        return Err(unavailable("本机 Ollama 未能完成请求，请刷新模型列表。"));
    }
    bytes = &bytes[split + 4..];
    let chunked = lines
        .filter_map(|line| line.split_once(':'))
        .any(|(key, value)| {
            key.eq_ignore_ascii_case("transfer-encoding")
                && value.trim().eq_ignore_ascii_case("chunked")
        });
    if !chunked {
        return Ok(bytes.to_vec());
    }
    let mut body = Vec::new();
    loop {
        let end = bytes
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(malformed)?;
        let length = std::str::from_utf8(&bytes[..end]).map_err(|_| malformed())?;
        let length = usize::from_str_radix(length.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| malformed())?;
        bytes = &bytes[end + 2..];
        if length == 0 {
            return Ok(body);
        }
        let chunk = bytes.get(..length).ok_or_else(malformed)?;
        body.extend_from_slice(chunk);
        bytes = bytes[length..]
            .strip_prefix(b"\r\n")
            .ok_or_else(malformed)?;
    }
}

fn request(
    addr: SocketAddr,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<Vec<u8>, TranslateError> {
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|_| unavailable("无法连接本机 Ollama，请启动服务后刷新。"))?;
    let io_error = |_| unavailable("本机 Ollama 未响应，请稍后重试。");
    stream.set_read_timeout(Some(timeout)).map_err(io_error)?;
    stream
        .set_write_timeout(Some(CONNECT_TIMEOUT))
        .map_err(io_error)?;
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).map_err(io_error)?;
    let mut response = Vec::new();
    stream
        .take((MAX_REPLY + 1) as u64)
        .read_to_end(&mut response)
        .map_err(io_error)?;
    if response.len() > MAX_REPLY {
        return Err(malformed());
    }
    response_body(&response)
}

#[derive(Deserialize)]
struct TagsResponse {
    models: Vec<TagsModel>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TagsModel {
    name: String,
    model: String,
    remote_host: Option<String>,
    remote_model: Option<String>,
}

fn valid_model(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._:/-".contains(&c))
        && !name.contains("..")
        && !name.contains("//")
        && !name.ends_with(['/', ':'])
        && !lower.ends_with(":cloud")
        && !lower.ends_with("-cloud")
}

fn models_at(addr: SocketAddr) -> Result<Vec<String>, TranslateError> {
    let bytes = request(addr, "/api/tags", None, CONNECT_TIMEOUT)?;
    let tags: TagsResponse = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    // A local Ollama installation can also expose remote model aliases.
    let mut names = tags
        .models
        .into_iter()
        .filter(|item| {
            item.remote_host.as_deref().unwrap_or_default().is_empty()
                && item.remote_model.as_deref().unwrap_or_default().is_empty()
        })
        .map(|item| {
            if item.name.is_empty() {
                item.model
            } else {
                item.name
            }
        })
        .filter(|name| valid_model(name))
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

pub fn installed_models() -> Result<Vec<String>, TranslateError> {
    models_at(endpoint())
}

pub fn probe_enhance_model() -> bool {
    installed_models().is_ok_and(|models| models.iter().any(|name| name == DEFAULT_MODEL))
}

pub struct OllamaTranslator {
    addr: SocketAddr,
    model: String,
    checked: bool,
}

impl OllamaTranslator {
    pub fn new() -> Self {
        Self {
            addr: endpoint(),
            model: DEFAULT_MODEL.into(),
            checked: false,
        }
    }

    pub fn new_with_model(model: &str) -> Result<Self, TranslateError> {
        Self::with_endpoint(model, endpoint())
    }

    fn with_endpoint(model: &str, addr: SocketAddr) -> Result<Self, TranslateError> {
        let mut engine = Self {
            addr,
            model: model.to_owned(),
            checked: false,
        };
        engine.check_model()?;
        Ok(engine)
    }

    fn check_model(&mut self) -> Result<(), TranslateError> {
        if !valid_model(&self.model) {
            return Err(unavailable("请选择有效的本机 Ollama 模型。"));
        }
        if !models_at(self.addr)?.contains(&self.model) {
            return Err(unavailable("所选模型不在本机列表中，请刷新并重新选择。"));
        }
        self.checked = true;
        Ok(())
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
        if !self.checked {
            self.check_model()?;
        }
        let src = super::embedded::lang_name(&req.source_lang);
        let dst = super::embedded::lang_name(&req.target_lang);
        let prompt = format!(
            "Translate the following {src} text into {dst}. Output ONLY the {dst} translation, one line, no explanations:\n{}",
            req.text
        );
        let body = serde_json::json!({
            "model": self.model,
            "prompt": prompt,
            "stream": false,
            "options": { "temperature": 0.1, "num_predict": 64 }
        })
        .to_string();
        let resp = request(self.addr, "/api/generate", Some(&body), IO_TIMEOUT)?;
        #[derive(Deserialize)]
        struct GenResponse {
            response: String,
        }
        let gen: GenResponse = serde_json::from_slice(&resp).map_err(|_| malformed())?;
        let trimmed = gen.response.trim().to_string();
        if trimmed.is_empty() {
            return Err(TranslateError::Inference("Ollama 没有返回译文。".into()));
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
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    const TAGS: &str = r#"{"models":[
        {"name":"qwen2.5:3b-instruct"}, {"name":"team/local:8b"}, {"model":"team/local:8b"},
        {"name":"remote:cloud"}, {"name":"remote:9b-cloud"},
        {"name":"alias","remote_host":"https://example.test"},
        {"name":"alias2","remote_model":"remote"}, {"name":""}, {"name":"../../bad"}
    ]}"#;

    // All tests bind an ephemeral mock. Nothing targets the user's Ollama service.
    fn mock(replies: Vec<&'static str>) -> (SocketAddr, thread::JoinHandle<Vec<(String, String)>>) {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = socket.local_addr().unwrap();
        let task = thread::spawn(move || {
            let mut seen = vec![];
            for reply in replies {
                let (mut stream, _) = socket.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut len = 0;
                loop {
                    let mut field = String::new();
                    reader.read_line(&mut field).unwrap();
                    if field.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = field.strip_prefix("Content-Length: ") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                seen.push((line.trim().to_owned(), String::from_utf8(body).unwrap()));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            seen
        });
        (addr, task)
    }

    #[test]
    fn list_local_only_and_reject_prefix_match() {
        let (addr, calls) = mock(vec![TAGS, TAGS]);
        assert_eq!(
            models_at(addr).unwrap(),
            ["qwen2.5:3b-instruct", "team/local:8b"]
        );
        assert!(OllamaTranslator::with_endpoint(DEFAULT_MODEL, addr).is_err());
        let requests = calls.join().unwrap();
        assert!(requests
            .iter()
            .all(|(line, body)| line == "GET /api/tags HTTP/1.1" && body.is_empty()));
    }

    #[test]
    fn selected_model_used_for_generation_without_repeated_probes() {
        let (addr, calls) = mock(vec![
            TAGS,
            r#"{"response":"你好"}"#,
            r#"{"response":"早上好"}"#,
        ]);
        let mut engine = OllamaTranslator::with_endpoint("team/local:8b", addr).unwrap();
        let req = TranslationRequest {
            line_id: "test".into(),
            source_lang: "en".into(),
            target_lang: "zh".into(),
            text: "hello".into(),
        };
        assert_eq!(engine.translate(&req).unwrap(), "你好");
        assert_eq!(engine.translate(&req).unwrap(), "早上好");
        let requests = calls.join().unwrap();
        for (line, body) in &requests[1..] {
            assert_eq!(line, "POST /api/generate HTTP/1.1");
            let json: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(json["model"], "team/local:8b");
            assert_eq!(json["stream"], false);
        }
    }

    #[test]
    fn decode_chunked_and_malformed_replies() {
        let body = response_body(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(body, b"abc");
        assert!(response_body(b"HTTP/1.1 500 Error\r\n\r\n200").is_err());
        assert!(
            response_body(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nff\r\nab")
                .is_err()
        );
        let (addr, calls) = mock(vec!["not json", r#"{"models":[]}"#]);
        assert!(models_at(addr).is_err());
        assert!(models_at(addr).unwrap().is_empty());
        calls.join().unwrap();
    }

    #[test]
    fn model_names_are_not_addresses() {
        for name in [
            "",
            "bad model",
            "a//b",
            "https://example.test",
            "bad\nmodel",
            "/x",
            "x:",
            "x:cloud",
            "x:2b-cloud",
            &"x".repeat(129),
        ] {
            assert!(!valid_model(name));
        }
        assert!(valid_model("team/Model_v2.5:Q4_K_M"));
    }
}
