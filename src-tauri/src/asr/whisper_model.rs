//! whisper 高精度档（T04）：模型下载管理。
//!
//! 模型不随包（内置 GGUF 已 ~1GB，whisper 档按需下载到
//! `~/Library/Application Support/live-subtitles/models/`，架构"模型文件目录"约定）。
//! 下载器：断点续传（HTTP Range）+ SHA256 校验 + 进度事件 + 可取消。
//! 网络访问遵循"显式动作"原则——只有用户在设置页点"下载"才发起请求，
//! 且只访问 HuggingFace ggerganov/whisper.cpp 这一个模型源。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use thiserror::Error;

/// 下载模型定义（whisper.cpp 官方 ggml 发布；多语言 base 档）
pub const MODEL_FILE: &str = "ggml-base.bin";
/// HF LFS x-linked-etag 即文件 SHA256（下载完成后校验）
pub const MODEL_SHA256: &str = "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe";
pub const MODEL_SIZE: u64 = 147_951_465;
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";

/// 模型管理错误（thiserror 分层 → error 事件 {code,userHint,detail}）
#[derive(Debug, Error)]
pub enum ModelError {
    /// HTTPS 请求失败（无 reqwest 重依赖——用 curl 子进程拉流，
    /// macOS 自带且跟随重定向；本机常年有 curl）
    #[error("下载请求失败: {0}")]
    Request(String),
    /// SHA256 校验失败
    #[error("模型校验失败（期望 {expected}，实际 {actual}）")]
    Checksum { expected: String, actual: String },
    /// 用户取消
    #[error("下载已取消")]
    Cancelled,
    /// 下载中重复发起
    #[error("已有下载在进行中")]
    AlreadyRunning,
    /// 模型文件缺失/损坏
    #[error("模型文件不可用: {0}")]
    Missing(String),
}

impl ModelError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Request(_) => "whisper-model-download-failed",
            Self::Checksum { .. } => "whisper-model-checksum-mismatch",
            Self::Cancelled => "whisper-model-cancelled",
            Self::AlreadyRunning => "whisper-model-download-running",
            Self::Missing(_) => "whisper-model-missing",
        }
    }

    pub fn user_hint(&self) -> String {
        match self {
            Self::Request(d) => format!("whisper 模型下载失败：{d}，请检查网络后重试"),
            Self::Checksum { .. } => "whisper 模型校验失败，已自动删除损坏文件，请重试下载".into(),
            Self::Cancelled => "whisper 模型下载已取消".into(),
            Self::AlreadyRunning => "whisper 模型正在下载中".into(),
            Self::Missing(_) => "whisper 模型未就绪，请先在设置页下载".into(),
        }
    }
}

/// 下载进度（事件 + 命令查询共用）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
    /// 0.0–1.0
    pub fraction: f64,
    /// 当前速度（bytes/s，短窗估计）
    pub bytes_per_sec: u64,
}

/// 下载状态机（commands 层持有；单下载实例互斥）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadState {
    Idle,
    Running,
    Done,
    Failed,
}

/// 进度回调（commands 层注入 emit 闭包；None = 测试静默）
pub type ProgressCallback = Box<dyn Fn(DownloadProgress) + Send>;

pub struct DownloadHandle {
    pub state: Mutex<DownloadState>,
    pub progress: Mutex<DownloadProgress>,
    pub cancel: Arc<AtomicBool>,
    /// 进度事件出口（commands 层注入 emit 闭包；None = 测试静默）
    pub on_progress: Mutex<Option<ProgressCallback>>,
}

impl Default for DownloadHandle {
    fn default() -> Self {
        Self {
            state: Mutex::new(DownloadState::Idle),
            progress: Mutex::new(DownloadProgress {
                downloaded: 0,
                total: MODEL_SIZE,
                fraction: 0.0,
                bytes_per_sec: 0,
            }),
            cancel: Arc::new(AtomicBool::new(false)),
            on_progress: Mutex::new(None),
        }
    }
}

/// 模型目录（`app_data_dir/models/`；调用方传入根）
pub fn models_dir(app_data: &Path) -> PathBuf {
    app_data.join("models")
}

/// 模型最终落盘路径
pub fn model_path(app_data: &Path) -> PathBuf {
    models_dir(app_data).join(MODEL_FILE)
}

/// 模型是否已就绪（存在 + 大小一致；SHA256 全量校验代价 ~1s，只在下载完成时做一次）
pub fn model_ready(app_data: &Path) -> bool {
    model_path(app_data).metadata().map(|m| m.len() == MODEL_SIZE).unwrap_or(false)
}

/// 临时分片路径（.part 后缀；断点续传的 append 目标）
fn part_path(app_data: &Path) -> PathBuf {
    models_dir(app_data).join(format!("{MODEL_FILE}.part"))
}

/// SHA256 全量校验（sha256 由 whisper-rs-sys 依赖树带进来的 ring 不保证；用系统 shasum 子进程
/// 避免新增重依赖——147MB 单次 ~0.3s，可接受）
fn sha256_file(path: &Path) -> Result<String, ModelError> {
    let out = std::process::Command::new("shasum")
        .arg("-a")
        .arg("256")
        .arg(path)
        .output()
        .map_err(|e| ModelError::Request(format!("shasum: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(stdout.split_whitespace().next().unwrap_or_default().to_lowercase())
}

/// 启动下载（后台线程 + 断点续传）。
/// 返回 false = 已有下载在跑（幂等拒绝）。
///
/// 实现说明：不引 reqwest（v0.3 移除了重 HTTP 依赖的既定倾向——ollama.rs 也是 std 最小客户端），
/// 用 `curl -C - --fail -sS -L` 子进程流式下载，`-C -` 自动从 .part 断点续传；
/// 进度通过 `-o` 落盘 + 轮询 .part 大小驱动（64Hz 上报，进度事件节流 0.5s）。
pub fn start_download(
    app_data: &Path,
    handle: &Arc<DownloadHandle>,
) -> Result<bool, ModelError> {
    {
        let mut st = handle.state.lock().unwrap_or_else(|e| e.into_inner());
        if *st == DownloadState::Running {
            return Ok(false);
        }
        *st = DownloadState::Running;
    }
    handle.cancel.store(false, Ordering::Release);
    {
        let mut p = handle.progress.lock().unwrap_or_else(|e| e.into_inner());
        *p = DownloadProgress {
            downloaded: part_size(app_data),
            total: MODEL_SIZE,
            fraction: 0.0,
            bytes_per_sec: 0,
        };
    }

    let app_data = app_data.to_path_buf();
    let handle = Arc::clone(handle);
    std::thread::Builder::new()
        .name("ls-whisper-dl".into())
        .spawn(move || {
            let result = download_blocking(&app_data, &handle);
            // 完成进度终值（成功路径）
            if result.is_ok() {
                let p = DownloadProgress {
                    downloaded: MODEL_SIZE,
                    total: MODEL_SIZE,
                    fraction: 1.0,
                    bytes_per_sec: 0,
                };
                *handle.progress.lock().unwrap_or_else(|e| e.into_inner()) = p.clone();
                emit_progress(&handle, p);
            }
            let mut st = handle.state.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Ok(()) => {
                    *st = DownloadState::Done;
                    log::info!("whisper model download done: {}", model_path(&app_data).display());
                }
                Err(e) => {
                    *st = DownloadState::Failed;
                    log::warn!("whisper model download failed: {e}");
                }
            }
        })
        .map_err(|e| ModelError::Request(format!("spawn: {e}")))?;
    Ok(true)
}

fn part_size(app_data: &Path) -> u64 {
    part_path(app_data).metadata().map(|m| m.len()).unwrap_or(0)
}

fn emit_progress(handle: &DownloadHandle, p: DownloadProgress) {
    if let Some(cb) = handle
        .on_progress
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        cb(p.clone());
    }
}

/// 阻塞下载体（后台线程内）
fn download_blocking(app_data: &Path, handle: &Arc<DownloadHandle>) -> Result<(), ModelError> {
    std::fs::create_dir_all(models_dir(app_data))
        .map_err(|e| ModelError::Request(format!("mkdir: {e}")))?;
    let part = part_path(app_data);
    let final_path = model_path(app_data);

    // 已完整则跳过下载直接校验（幂等）
    if part_size(app_data) >= MODEL_SIZE {
        finish_and_verify(app_data, &part, &final_path)?;
        return Ok(());
    }

    // curl 断点续传承接 .part（-C -）；--fail 让 4xx/5xx 走错误退出码而非落盘错误页
    let mut child = std::process::Command::new("curl")
        .arg("-sS")
        .arg("-L")
        .arg("--fail")
        .arg("-C")
        .arg("-")
        .arg("-o")
        .arg(&part)
        .arg(MODEL_URL)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| ModelError::Request(format!("curl spawn: {e}")))?;

    // 轮询 .part 大小驱动进度（250ms 窗口 → bytes/s）
    let poll = Duration::from_millis(250);
    let mut last_size = part_size(app_data);
    let mut last_t = std::time::Instant::now();
    loop {
        if handle.cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            let mut st = handle.state.lock().unwrap_or_else(|e| e.into_inner());
            *st = DownloadState::Idle;
            return Err(ModelError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    // 保留 .part 供续传
                    return Err(ModelError::Request(format!(
                        "curl exit {status}（已下载 {} 字节，续传保留）",
                        part_size(app_data)
                    )));
                }
                break;
            }
            Ok(None) => {}
            Err(e) => return Err(ModelError::Request(format!("curl wait: {e}"))),
        }
        let cur = part_size(app_data);
        let now = std::time::Instant::now();
        let dt = now.duration_since(last_t).as_secs_f64();
        if dt >= 0.25 {
            let bps = ((cur.saturating_sub(last_size)) as f64 / dt) as u64;
            let p = DownloadProgress {
                downloaded: cur,
                total: MODEL_SIZE,
                fraction: (cur as f64 / MODEL_SIZE as f64).clamp(0.0, 1.0),
                bytes_per_sec: bps,
            };
            *handle.progress.lock().unwrap_or_else(|e| e.into_inner()) = p.clone();
            emit_progress(handle, p);
            last_size = cur;
            last_t = now;
        }
        std::thread::sleep(poll);
    }

    finish_and_verify(app_data, &part, &final_path)
}

/// 尺寸+SHA256 校验 → 原子改名到最终路径（_app_data 保留签名对称：调试日志路径用）
fn finish_and_verify(_app_data: &Path, part: &Path, final_path: &Path) -> Result<(), ModelError> {
    let size = part.metadata().map(|m| m.len()).unwrap_or(0);
    if size != MODEL_SIZE {
        return Err(ModelError::Request(format!(
            "下载尺寸不符（{size} ≠ {MODEL_SIZE}），.part 已保留供续传"
        )));
    }
    let actual = sha256_file(part)?;
    if actual != MODEL_SHA256 {
        let _ = std::fs::remove_file(part);
        return Err(ModelError::Checksum {
            expected: MODEL_SHA256.into(),
            actual,
        });
    }
    // 原子改名（同卷）
    std::fs::rename(part, final_path)
        .map_err(|e| ModelError::Request(format!("rename: {e}")))?;
    Ok(())
}

/// 取消下载（幂等；.part 保留供下次续传）
pub fn cancel_download(handle: &Arc<DownloadHandle>) {
    handle.cancel.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_constants_consistent() {
        // 大小与 SHA 长度自检（防手滑改错）
        assert_eq!(MODEL_SHA256.len(), 64);
        assert!(MODEL_URL.starts_with("https://"));
    }

    /// 编译期常量自检：base 模型应 ~148MB
    const _: () = assert!(MODEL_SIZE > 100_000_000);

    #[test]
    fn ready_requires_exact_size() {
        let dir = std::env::temp_dir().join(format!("ls-model-test-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!model_ready(&dir));
        std::fs::create_dir_all(models_dir(&dir)).unwrap();
        // 尺寸不符 → not ready
        std::fs::write(model_path(&dir), vec![0u8; 1024]).unwrap();
        assert!(!model_ready(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn error_codes_stable() {
        assert_eq!(
            ModelError::Checksum {
                expected: "a".into(),
                actual: "b".into()
            }
            .code(),
            "whisper-model-checksum-mismatch"
        );
        assert!(ModelError::Cancelled.user_hint().contains("取消"));
    }

    #[test]
    fn download_state_rejects_duplicate_start() {
        let dir = std::env::temp_dir().join(format!("ls-model-dl-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let handle = Arc::new(DownloadHandle::default());
        *handle.state.lock().unwrap() = DownloadState::Running;
        assert!(matches!(
            start_download(&dir, &handle),
            Ok(false) | Err(ModelError::AlreadyRunning)
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 端到端校验路径（本机手动素材：真实模型 .part → finish_and_verify 全链）
    #[test]
    #[ignore = "需本机已下载模型副本（/tmp/ls-whisper-smoke/ggml-base.bin）"]
    fn finish_and_verify_real_model_end_to_end() {
        let src = std::path::Path::new("/tmp/ls-whisper-smoke/ggml-base.bin");
        if !src.exists() {
            eprintln!("SKIP: 真实模型不在本机");
            return;
        }
        let dir = std::env::temp_dir().join(format!("ls-model-verify-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(models_dir(&dir)).unwrap();
        let part = part_path(&dir);
        std::fs::copy(src, &part).unwrap();
        let final_path = model_path(&dir);
        finish_and_verify(&dir, &part, &final_path).expect("真实模型应通过尺寸+SHA256 校验");
        assert!(model_ready(&dir), "校验后模型应就绪");
        assert!(!part.exists(), ".part 应被改名移走");
        // 校验失败路径：截断文件应被拒
        std::fs::write(&final_path, vec![0u8; 1024]).unwrap();
        assert!(!model_ready(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
