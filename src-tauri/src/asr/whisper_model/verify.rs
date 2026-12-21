//! Hash in chunks with macOS CommonCrypto, without spawning a shell or loading
//! an entire model into memory. A cancelled hash never publishes a model.
use super::{DownloadHandle, ModelError, WhisperModel};
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;

// CommonCrypto/CommonDigest.h defines CC_LONG as uint32_t.
#[repr(C)]
#[derive(Default)]
struct Sha256Context {
    count: [u32; 2],
    hash: [u32; 8],
    buffer: [u32; 16],
}

extern "C" {
    fn CC_SHA256_Init(ctx: *mut Sha256Context) -> i32;
    fn CC_SHA256_Update(ctx: *mut Sha256Context, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(digest: *mut u8, ctx: *mut Sha256Context) -> i32;
}

fn hash(file: &mut File, handle: Option<&DownloadHandle>) -> Result<String, ModelError> {
    let mut ctx = Sha256Context::default();
    let mut buffer = vec![0u8; 512 * 1024];
    let mut digest = [0u8; 32];
    let check = |code| {
        if code == 1 {
            Ok(())
        } else {
            Err(ModelError::Hash)
        }
    };
    // SAFETY: buffers are live across each synchronous call, all chunk lengths
    // fit in CC_LONG and the digest output is exactly CC_SHA256_DIGEST_LENGTH.
    check(unsafe { CC_SHA256_Init(&mut ctx) })?;
    loop {
        if let Some(handle) = handle {
            handle.check_cancelled()?;
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        check(unsafe { CC_SHA256_Update(&mut ctx, buffer.as_ptr(), n as u32) })?;
    }
    check(unsafe { CC_SHA256_Final(digest.as_mut_ptr(), &mut ctx) })?;
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

fn stamp(path: &Path) -> Result<Stamp, ModelError> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(ModelError::Unsupported);
    }
    Ok(Stamp::from(&meta))
}

// At most one entry per model. Never hold this lock across disk IO. Recheck
// on process launch, replacement, in-place edits or metadata changes.
static CACHE: Mutex<Vec<(WhisperModel, Stamp, bool)>> = Mutex::new(Vec::new());

fn remember(model: WhisperModel, stamp: Stamp, valid: bool) {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(key, _, _)| *key != model);
    cache.push((model, stamp, valid));
}

impl WhisperModel {
    pub fn ready(self, app_data: &Path) -> bool {
        if !fs::symlink_metadata(super::models_dir(app_data)).is_ok_and(|m| m.is_dir()) {
            return false;
        }
        let path = self.path(app_data);
        let Ok(current) = stamp(&path) else {
            return false;
        };
        if current.size != self.size() {
            return false;
        }
        if let Some((_, _, valid)) = CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(key, stamped, _)| *key == self && *stamped == current)
        {
            return *valid;
        }
        let result = verify(&path, self.size(), self.sha256(), None);
        if result.is_ok() || matches!(result, Err(ModelError::Checksum { .. })) {
            remember(self, current, result.is_ok());
        }
        result.is_ok()
    }
}

fn verify(
    path: &Path,
    expected_size: u64,
    expected_hash: &str,
    handle: Option<&DownloadHandle>,
) -> Result<Stamp, ModelError> {
    let mut file = super::open_regular(path)?;
    let before = Stamp::from(&file.metadata()?);
    if before.size != expected_size {
        return Err(ModelError::Size);
    }
    let actual = hash(&mut file, handle)?;
    if before != stamp(path)? {
        return Err(ModelError::Changed);
    }
    if actual != expected_hash {
        return Err(ModelError::Checksum {
            expected: expected_hash.into(),
            actual,
        });
    }
    Ok(before)
}

fn install_verified(
    staging: &Path,
    target: &Path,
    size: u64,
    sha: &str,
    handle: &DownloadHandle,
) -> Result<Stamp, ModelError> {
    let verified = verify(staging, size, sha, Some(handle))?;
    handle.check_cancelled()?;
    if staging != target {
        fs::rename(staging, target)?;
    }
    let current = stamp(target)?;
    // rename may update ctime, but must preserve the verified inode and data.
    if (Stamp {
        changed: verified.changed,
        ..current
    }) != verified
    {
        return Err(ModelError::Changed);
    }
    Ok(current)
}

/// Only verified files enter the model directory under a loadable filename.
/// The staging file is on the same volume, so an old valid model stays usable
/// until the very last rename, including during cancellation.
pub(super) fn publish(
    model: WhisperModel,
    staging: &Path,
    app_data: &Path,
    handle: &DownloadHandle,
) -> Result<(), ModelError> {
    let current = install_verified(
        staging,
        &model.path(app_data),
        model.size(),
        model.sha256(),
        handle,
    )?;
    remember(model, current, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_sha256_fixture_and_cancellation() {
        let path = std::env::temp_dir().join(format!("ls-hash-test-{}", ulid::Ulid::new()));
        fs::write(&path, b"abc").unwrap();
        const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        verify(&path, 3, SHA, None).unwrap();
        assert!(matches!(verify(&path, 4, SHA, None), Err(ModelError::Size)));
        let handle = DownloadHandle::default();
        handle
            .cancel
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(matches!(
            verify(&path, 3, SHA, Some(&handle)),
            Err(ModelError::Cancelled)
        ));
        let dest = path.with_extension("installed");
        fs::write(&dest, b"old").unwrap();
        assert!(matches!(
            install_verified(&path, &dest, 3, SHA, &handle),
            Err(ModelError::Cancelled)
        ));
        handle
            .cancel
            .store(false, std::sync::atomic::Ordering::Release);
        assert!(matches!(
            install_verified(&path, &dest, 3, "incorrect", &handle),
            Err(ModelError::Checksum { .. })
        ));
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        install_verified(&path, &dest, 3, SHA, &handle).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"abc");
        assert!(!path.exists());
        fs::remove_file(&dest).unwrap();
    }
}
