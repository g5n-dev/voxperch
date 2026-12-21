//! Multilingual whisper.cpp weights. Network access is confined to an explicit
//! download. Imports use a separate local staging file and never move the source.

mod catalog;
mod verify;

pub use catalog::{WhisperModel, ALL};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use thiserror::Error;

// Keep earlier clients and installations on the existing Base filename.
pub const MODEL_FILE: &str = WhisperModel::Base.file();
pub const MODEL_SIZE: u64 = WhisperModel::Base.size();
pub const MODEL_SHA256: &str = WhisperModel::Base.sha256();

pub fn models_dir(app_data: &Path) -> PathBuf {
    app_data.join("models")
}
pub fn model_path(app_data: &Path) -> PathBuf {
    WhisperModel::Base.path(app_data)
}
pub fn model_ready(app_data: &Path) -> bool {
    WhisperModel::Base.ready(app_data)
}

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("Whisper 模型下载失败（{0}），请检查网络后重试。")]
    Request(String),
    #[error("模型校验失败，期望 {expected}，实际 {actual}")]
    Checksum { expected: String, actual: String },
    #[error("已取消模型任务。")]
    Cancelled,
    #[error("已有模型正在下载或导入，请稍后再试。")]
    AlreadyRunning,
    #[error("模型文件不可用：{0}")]
    Missing(String),
    #[error(
        "请选择官方多语言 Whisper GGML 文件，支持 Tiny、Base、Small、Medium 和 Large v3 Turbo。"
    )]
    Unsupported,
    #[error("模型大小与官方文件不符，请检查文件是否完整。")]
    Size,
    #[error("模型文件在校验期间发生了变化，请重试。")]
    Changed,
    #[error("无法完成模型 SHA-256 校验，请重试。")]
    Hash,
    #[error("无法读写模型文件，请检查磁盘空间和文件权限。")]
    Io(#[from] std::io::Error),
}

impl ModelError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Request(_) => "whisper-model-download-failed",
            Self::Checksum { .. } | Self::Hash | Self::Changed => "whisper-model-checksum-mismatch",
            Self::Cancelled => "whisper-model-cancelled",
            Self::AlreadyRunning => "whisper-model-download-running",
            Self::Missing(_) => "whisper-model-missing",
            Self::Unsupported | Self::Size => "whisper-model-unsupported",
            Self::Io(_) => "whisper-model-file-error",
        }
    }

    pub fn user_hint(&self) -> String {
        match self {
            Self::Checksum { .. } => "模型校验失败，请使用官方原版文件或重新下载。".into(),
            Self::Io(error) if error.raw_os_error() == Some(libc::ENOSPC) => {
                "磁盘空间不足，请先腾出空间再重试。".into()
            }
            _ => self.to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub model: Option<WhisperModel>,
    pub downloaded: u64,
    pub total: u64,
    pub fraction: f64,
    pub bytes_per_sec: u64,
}

impl DownloadProgress {
    fn new(model: Option<WhisperModel>, downloaded: u64, speed: u64) -> Self {
        let total = model.unwrap_or_default().size();
        Self {
            model,
            downloaded,
            total,
            bytes_per_sec: speed,
            fraction: (downloaded as f64 / total as f64).min(1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadState {
    Idle,
    Running,
    Done,
    Failed,
}

pub type ProgressCallback = Box<dyn Fn(DownloadProgress) + Send>;

pub struct DownloadHandle {
    pub state: Mutex<DownloadState>,
    pub progress: Mutex<DownloadProgress>,
    error: Mutex<Option<String>>,
    cancel: AtomicBool,
    pub on_progress: Mutex<Option<ProgressCallback>>,
}

impl Default for DownloadHandle {
    fn default() -> Self {
        Self {
            state: Mutex::new(DownloadState::Idle),
            progress: Mutex::new(DownloadProgress::new(None, 0, 0)),
            error: Mutex::new(None),
            cancel: AtomicBool::new(false),
            on_progress: Mutex::new(None),
        }
    }
}

impl DownloadHandle {
    pub fn snapshot(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let error = self.error.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({
            "model":progress.model, "downloading":*state==DownloadState::Running,
            "progress":*progress, "error":*error
        })
    }

    // Hold the state lock across the whole transition, including cancellation
    // reset. Neither a second import nor a late cancellation can steal a job.
    fn begin(&self, model: Option<WhisperModel>) -> Result<(), ModelError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *state == DownloadState::Running {
            return Err(ModelError::AlreadyRunning);
        }
        self.cancel.store(false, Ordering::Release);
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) =
            DownloadProgress::new(model, 0, 0);
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *state = DownloadState::Running;
        Ok(())
    }

    fn check_cancelled(&self) -> Result<(), ModelError> {
        if self.cancel.load(Ordering::Acquire) {
            Err(ModelError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn notify(&self, progress: DownloadProgress) {
        let callback = self
            .on_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(cb) = callback {
            cb(progress);
            let mut slot = self.on_progress.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(cb);
            }
        }
    }

    fn update(&self, model: WhisperModel, bytes: u64, speed: u64) {
        let progress = DownloadProgress::new(Some(model), bytes, speed);
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = progress.clone();
        self.notify(progress);
    }

    fn finish(&self, result: Result<WhisperModel, ModelError>) -> Result<WhisperModel, ModelError> {
        let progress = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
            progress.bytes_per_sec = 0;
            *state = match &result {
                Ok(model) => {
                    *progress = DownloadProgress::new(Some(*model), model.size(), 0);
                    DownloadState::Done
                }
                Err(e) => {
                    *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.user_hint());
                    if matches!(e, ModelError::Cancelled) {
                        DownloadState::Idle
                    } else {
                        DownloadState::Failed
                    }
                }
            };
            progress.clone()
        };
        self.notify(progress);
        result
    }
}

pub fn cancel_download(handle: &Arc<DownloadHandle>) {
    let state = handle.state.lock().unwrap_or_else(|e| e.into_inner());
    if *state == DownloadState::Running {
        handle.cancel.store(true, Ordering::Release);
    }
}

fn prepare_dir(app_data: &Path) -> Result<PathBuf, ModelError> {
    let dir = models_dir(app_data);
    fs::create_dir_all(&dir)?;
    if !fs::symlink_metadata(&dir)?.is_dir() {
        return Err(ModelError::Unsupported);
    }
    Ok(dir)
}

fn open_regular(path: &Path) -> Result<File, ModelError> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(ModelError::Unsupported);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(ModelError::Unsupported);
    }
    Ok(file)
}

struct Rate {
    bytes: u64,
    time: Instant,
}

impl Rate {
    fn new(bytes: u64) -> Self {
        Self {
            bytes,
            time: Instant::now(),
        }
    }

    fn report(&mut self, handle: &DownloadHandle, model: WhisperModel, bytes: u64) {
        let elapsed = self.time.elapsed();
        if elapsed >= Duration::from_millis(250) {
            let speed = (bytes.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64()) as u64;
            handle.update(model, bytes, speed);
            *self = Self::new(bytes);
        }
    }
}

/// Imports only user-chosen files. The filename is never used as a destination;
/// model identity comes from an exact official length followed by SHA-256.
pub fn import_model(
    app_data: &Path,
    source: &Path,
    handle: &Arc<DownloadHandle>,
) -> Result<WhisperModel, ModelError> {
    handle.begin(None)?;
    let result = (|| {
        // Hugging Face's local cache often uses a symlink to a regular blob.
        // Resolve only the user's selected input, never a staging path.
        let mut input = open_regular(&source.canonicalize()?)?;
        let input_meta = input.metadata()?;
        let len = input_meta.len();
        let model = ALL
            .iter()
            .copied()
            .find(|m| m.size() == len)
            .ok_or(ModelError::Unsupported)?;
        handle.update(model, 0, 0);
        let dir = prepare_dir(app_data)?;
        let target = model.path(app_data);
        if fs::symlink_metadata(&target)
            .is_ok_and(|m| m.dev() == input_meta.dev() && m.ino() == input_meta.ino())
        {
            // The selection is already the managed file: verify it in place.
            verify::publish(model, &target, app_data, handle)?;
            return Ok(model);
        }
        let stage = dir.join(format!(".{}.{}.import", model.file(), ulid::Ulid::new()));
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage)?;
        let result = (|| {
            let mut buffer = vec![0u8; 512 * 1024];
            let mut copied = 0u64;
            let mut rate = Rate::new(0);
            loop {
                handle.check_cancelled()?;
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                copied += n as u64;
                if copied > len {
                    return Err(ModelError::Changed);
                }
                output.write_all(&buffer[..n])?;
                rate.report(handle, model, copied);
            }
            output.sync_all()?;
            drop(output);
            verify::publish(model, &stage, app_data, handle)?;
            Ok(model)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&stage);
        }
        result
    })();
    handle.finish(result)
}

impl WhisperModel {
    pub fn start_download(
        self,
        app_data: &Path,
        handle: &Arc<DownloadHandle>,
    ) -> Result<(), ModelError> {
        handle.begin(Some(self))?;
        let root = app_data.to_owned();
        let worker = handle.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("ls-whisper-dl".into())
            .spawn(move || {
                let result = self.download(&root, &worker).map(|()| self);
                let _ = worker.finish(result);
            })
        {
            return handle.finish(Err(e.into())).map(|_| ());
        }
        Ok(())
    }

    fn download(self, app_data: &Path, handle: &DownloadHandle) -> Result<(), ModelError> {
        handle.check_cancelled()?;
        prepare_dir(app_data)?;
        if self.ready(app_data) {
            return handle.check_cancelled();
        }
        let part = self.partial(app_data);
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&part)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(ModelError::Unsupported);
        }
        let start = meta.len();
        if start > self.size() {
            fs::remove_file(&part)?;
            return Err(ModelError::Size);
        }
        if start < self.size() {
            self.fetch(file, start, handle)?;
        }
        let result = verify::publish(self, &part, app_data, handle);
        if matches!(result, Err(ModelError::Checksum { .. })) {
            let _ = fs::remove_file(part);
        }
        result
    }

    fn fetch(self, file: File, start: u64, handle: &DownloadHandle) -> Result<(), ModelError> {
        handle.update(self, start, 0);
        handle.check_cancelled()?;
        // Disable user curlrc, restrict redirects to HTTPS and hand curl an
        // already-open append-only FD, never a user-provided path or URL.
        let mut child = Command::new("/usr/bin/curl")
            .args([
                "-q",
                "--silent",
                "--location",
                "--fail",
                "--proto",
                "=https",
                "--connect-timeout",
                "15",
                "--speed-limit",
                "512",
                "--speed-time",
                "45",
                "--max-time",
                "7200",
                "--max-filesize",
            ])
            .arg(self.size().to_string())
            .arg("--continue-at")
            .arg(start.to_string())
            .arg(self.url())
            .stdin(Stdio::null())
            .stdout(Stdio::from(file.try_clone()?))
            .stderr(Stdio::null())
            .spawn()?;
        self.monitor(&mut child, &file, start, handle)
    }

    fn monitor(
        self,
        child: &mut std::process::Child,
        file: &File,
        start: u64,
        handle: &DownloadHandle,
    ) -> Result<(), ModelError> {
        let mut rate = Rate::new(start);
        let result = (|| loop {
            handle.check_cancelled()?;
            let size = file.metadata()?.len();
            if size > self.size() {
                return Err(ModelError::Size);
            }
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(ModelError::Request(format!("curl {status}")))
                };
            }
            rate.report(handle, self, size);
            std::thread::sleep(Duration::from_millis(150));
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

pub fn start_download(app_data: &Path, handle: &Arc<DownloadHandle>) -> Result<bool, ModelError> {
    match WhisperModel::Base.start_download(app_data, handle) {
        Ok(()) => Ok(true),
        Err(ModelError::AlreadyRunning) => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests;
