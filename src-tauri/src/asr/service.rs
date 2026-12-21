//! Explicit, memory-only audio transcription destination. The native HTTP
//! client accepts one user-specified endpoint and refuses all redirects.
use super::whisper::{SegEvent, Segmenter};
use super::{AsrError, AsrSink};
use std::ffi::{c_char, CString};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

pub struct AudioService {
    pub id: String,
    pub endpoint: String,
    pub model: String,
    key: CString,
}

pub fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model.as_bytes()[0].is_ascii_alphanumeric()
        && model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._:/-".contains(&c))
        && !model.contains("//")
        && !model.contains("..")
        && !model.ends_with(['/', ':'])
}

impl AudioService {
    pub fn new(base: &str, model: &str, key: &str) -> Result<Self, String> {
        let base = base.trim().trim_end_matches('/');
        let model = model.trim();
        if !valid_model(model) {
            return Err("请检查模型名，最多 128 个字符。".into());
        }
        if base.len() > 2048
            || base.contains(['?', '#', '@', '\\'])
            || base.chars().any(char::is_whitespace)
        {
            return Err("服务地址不能含凭据、空格、查询参数或片段。".into());
        }
        let url = tauri::Url::parse(base).map_err(|_| "请输入完整的服务地址。")?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if url.host_str().is_none() || !(url.scheme() == "https" || local && url.scheme() == "http")
        {
            return Err("请使用 HTTPS 服务地址。本机 localhost 或 127.0.0.1 可使用 HTTP。".into());
        }
        let mut endpoint = url.as_str().trim_end_matches('/').to_string();
        if !endpoint.ends_with("/audio/transcriptions") {
            endpoint.push_str("/audio/transcriptions");
        }
        let key = key.trim();
        if key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("请检查 API Key，不能含空格或换行。".into());
        }
        Ok(Self {
            id: ulid::Ulid::new().to_string(),
            endpoint,
            model: model.to_owned(),
            key: CString::new(key).map_err(|_| "无效的 API Key")?,
        })
    }
    fn recognize(
        &self,
        speech: &[f32],
        language: &str,
        stop: &AtomicBool,
    ) -> Result<String, &'static str> {
        let boundary = format!("ls-{}", ulid::Ulid::new());
        let data = multipart(speech, language, &self.model, &boundary);
        let endpoint = CString::new(self.endpoint.as_str()).unwrap();
        let separator = CString::new(boundary).unwrap();
        let mut response = vec![0u8; 262144];
        let mut count = 0usize;
        // Synchronous call on the upload thread. No pointer is retained by URLSession.
        let status = unsafe {
            ls_send_audio(
                endpoint.as_ptr(),
                self.key.as_ptr(),
                separator.as_ptr(),
                data.as_ptr(),
                data.len(),
                stop,
                is_cancelled,
                response.as_mut_ptr(),
                response.len(),
                &mut count,
            )
        };
        match status {
            200..=299 => {
                let result = serde_json::from_slice::<serde_json::Value>(&response[..count]).ok();
                let text = result
                    .as_ref()
                    .and_then(|json| json.get("text")?.as_str())
                    .ok_or("转写服务没有返回 JSON text 字段，请检查接口类型。")?;
                if text.len() > 32768 {
                    return Err("转写结果过长，请检查服务。");
                }
                Ok(text.trim().to_string())
            }
            401 | 403 => Err("转写服务拒绝访问，请检查 API Key 和模型权限。"),
            300..=399 => Err("为保护音频，已拒绝跳转。请填写最终服务地址。"),
            400 | 404 | 422 => Err("转写接口或模型不可用，请核对服务地址和模型名。"),
            429 => Err("转写服务已限流，请稍后重试或选用本机模型。"),
            _ => Err("转写服务连接失败，请检查地址和网络，或切回本机识别。"),
        }
    }
}

extern "C" {
    fn ls_send_audio(
        endpoint: *const c_char,
        token: *const c_char,
        boundary: *const c_char,
        data: *const u8,
        length: usize,
        stop: *const AtomicBool,
        cancelled: extern "C" fn(*const AtomicBool) -> bool,
        output: *mut u8,
        capacity: usize,
        count: *mut usize,
    ) -> i32;
}
extern "C" fn is_cancelled(stop: *const AtomicBool) -> bool {
    unsafe { (*stop).load(Ordering::Acquire) }
}

fn multipart(samples: &[f32], language: &str, model: &str, boundary: &str) -> Vec<u8> {
    let mut data = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
        --{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{language}\r\n\
        --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
    let bytes = samples.len() as u32 * 2;
    data.reserve(bytes as usize + 96);
    data.extend(b"RIFF");
    data.extend((bytes + 36).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16u32.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(16000u32.to_le_bytes());
    data.extend(32000u32.to_le_bytes());
    data.extend(2u16.to_le_bytes());
    data.extend(16u16.to_le_bytes());
    data.extend(b"data");
    data.extend(bytes.to_le_bytes());
    for x in samples {
        data.extend(((x.clamp(-1., 1.) * 32767.).round() as i16).to_le_bytes());
    }
    data.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    data
}

// The segmentation worker drains the PCM stream even if the remote endpoint
// stalls. One active upload, at most two waiting. Never flush new audio on stop.
pub fn run(
    service: Arc<AudioService>,
    language: String,
    samples: mpsc::Receiver<Vec<f32>>,
    sink: Arc<dyn AsrSink>,
    stop: Arc<AtomicBool>,
) {
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(2);
    std::thread::scope(|scope| {
        let receiver = rx;
        let endpoint = &service;
        let cancelled = &stop;
        let result_sink = &sink;
        scope.spawn(move || {
            while let Ok(segment) = receiver.recv() {
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                let reply = endpoint.recognize(&segment, &language, cancelled);
                if cancelled.load(Ordering::Acquire) {
                    break;
                }
                match reply {
                    Ok(text) if !text.is_empty() => result_sink.final_result(&text),
                    Ok(_) => (),
                    Err(reason) => {
                        if !cancelled.swap(true, Ordering::AcqRel) {
                            result_sink.asr_error(&AsrError::AudioService(reason));
                        }
                        break;
                    }
                }
            }
        });
        let mut segments = Segmenter::new();
        while !stop.load(Ordering::Acquire) {
            match samples.recv_timeout(Duration::from_millis(100)) {
                Ok(chunk) => {
                    if let SegEvent::Segment(audio) = segments.push(&chunk) {
                        match tx.try_send(audio) {
                            Ok(()) => (),
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                            Err(mpsc::TrySendError::Full(_)) => {
                                if !stop.swap(true, Ordering::AcqRel) {
                                    sink.asr_error(&AsrError::AudioService(
                                        "转写服务跟不上播放速度，请切换到本机识别。",
                                    ));
                                }
                                break;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        drop(tx);
    });
}

#[cfg(test)]
mod tests;
