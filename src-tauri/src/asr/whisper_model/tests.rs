//! Pure local fixtures. No model downloads or access to the app's own data.
use super::*;
use std::os::unix::fs::symlink;

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ls-whisper-test-{}", ulid::Ulid::new()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn catalogue_is_multilingual_unique_and_base_compatible() {
    let root = Path::new("/test");
    assert_eq!(WhisperModel::default(), WhisperModel::Base);
    assert_eq!(model_path(root), Path::new("/test/models/ggml-base.bin"));
    assert_eq!(MODEL_SIZE, 147_951_465);
    assert_eq!(
        MODEL_SHA256,
        "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"
    );
    assert_eq!(
        serde_json::json!(ALL),
        serde_json::json!(["tiny", "base", "small", "medium", "largev3turbo"])
    );
    assert!(serde_json::from_str::<WhisperModel>(r#""../base""#).is_err());
    for (i, &m) in ALL.iter().enumerate() {
        assert!(m
            .url()
            .starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/"));
        assert_eq!(m.sha256().len(), 64);
        assert!(m.sha256().bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(m.url().ends_with(m.file()) && !m.file().contains(".en."));
        assert!(ALL[..i]
            .iter()
            .all(|other| other.size() != m.size() && other.partial(root) != m.partial(root)));
        assert_eq!(
            serde_json::from_value::<WhisperModel>(serde_json::json!(m)).unwrap(),
            m
        );
    }
}

#[test]
fn invalid_file_or_symlink_never_replaces_an_existing_model() {
    let temp = TempDir::new();
    let data = &temp.0;
    let src = data.join("ggml-base.bin");
    let handle = Arc::new(DownloadHandle::default());
    prepare_dir(data).unwrap();
    fs::write(model_path(data), b"installed").unwrap();
    fs::write(&src, b"bad").unwrap();
    assert!(!model_ready(data));
    assert!(matches!(
        import_model(data, &src, &handle),
        Err(ModelError::Unsupported)
    ));
    assert_eq!(fs::read(&src).unwrap(), b"bad");
    assert_eq!(fs::read(model_path(data)).unwrap(), b"installed");
    let snapshot = handle.snapshot();
    assert_eq!(snapshot["downloading"], false);
    assert!(snapshot["error"].is_string());
    let link = data.join("other.bin");
    symlink(&src, &link).unwrap();
    assert!(matches!(
        import_model(data, &link, &handle),
        Err(ModelError::Unsupported)
    ));
}

#[test]
fn busy_handle_blocks_import_and_other_downloads_then_resets_error() {
    let temp = TempDir::new();
    let handle = Arc::new(DownloadHandle::default());
    handle.begin(Some(WhisperModel::Small)).unwrap();
    assert!(!start_download(&temp.0, &handle).unwrap());
    assert!(matches!(
        WhisperModel::Medium.start_download(&temp.0, &handle),
        Err(ModelError::AlreadyRunning)
    ));
    assert!(matches!(
        import_model(&temp.0, &temp.0, &handle),
        Err(ModelError::AlreadyRunning)
    ));
    let state = handle.snapshot();
    assert_eq!(state["model"], "small");
    assert_eq!(state["downloading"], true);
    assert_eq!(state["progress"]["total"], WhisperModel::Small.size());
    cancel_download(&handle);
    assert!(handle.check_cancelled().is_err());
    handle.finish(Err(ModelError::Cancelled)).unwrap_err();
    assert!(handle.snapshot()["error"]
        .as_str()
        .unwrap()
        .contains("取消"));
    handle.begin(Some(WhisperModel::Medium)).unwrap();
    handle.check_cancelled().unwrap();
    handle.finish(Ok(WhisperModel::Medium)).unwrap();
    let done = handle.snapshot();
    assert_eq!(done["model"], "medium");
    assert!(done["error"].is_null());
    assert_eq!(done["progress"]["fraction"], 1.0);
}

#[test]
fn import_detects_model_from_size_and_cancels_without_altering_original_or_resume() {
    let temp = TempDir::new();
    let data = &temp.0;
    let model = WhisperModel::Tiny;
    let src = data.join("任意名称.bin");
    File::create(&src).unwrap().set_len(model.size()).unwrap(); // sparse fixture
    prepare_dir(data).unwrap();
    fs::write(model.partial(data), b"resume").unwrap();
    let handle = Arc::new(DownloadHandle::default());
    let weak = Arc::downgrade(&handle);
    *handle.on_progress.lock().unwrap() = Some(Box::new(move |p| {
        assert_eq!(p.model, Some(model));
        let handle = weak.upgrade().unwrap();
        if handle.snapshot()["downloading"] == true {
            cancel_download(&handle);
        }
    }));
    assert!(matches!(
        import_model(data, &src, &handle),
        Err(ModelError::Cancelled)
    ));
    assert_eq!(handle.snapshot()["model"], "tiny");
    assert_eq!(fs::metadata(&src).unwrap().len(), model.size());
    assert_eq!(fs::read(model.partial(data)).unwrap(), b"resume");
    assert_eq!(fs::read_dir(models_dir(data)).unwrap().count(), 1);
    assert!(!model.ready(data));
}

#[test]
fn same_size_corruption_never_counts_as_installed_or_replaces_the_target() {
    let temp = TempDir::new();
    let data = &temp.0;
    let model = WhisperModel::Tiny;
    prepare_dir(data).unwrap();
    let target = model.path(data);
    File::create(&target)
        .unwrap()
        .set_len(model.size())
        .unwrap();
    assert!(!model.ready(data));
    let metadata = fs::metadata(&target).unwrap();
    let src = data.join("same-size.bin");
    File::create(&src).unwrap().set_len(model.size()).unwrap();
    let handle = Arc::new(DownloadHandle::default());
    let err = import_model(data, &src, &handle).unwrap_err();
    assert_eq!(err.code(), "whisper-model-checksum-mismatch");
    assert_eq!(fs::metadata(&target).unwrap().ino(), metadata.ino());
    assert_eq!(fs::metadata(&src).unwrap().len(), model.size());
    assert_eq!(fs::read_dir(models_dir(data)).unwrap().count(), 1);
}

#[test]
fn background_failure_releases_slot_and_preserves_failure_context() {
    let temp = TempDir::new();
    let handle = Arc::new(DownloadHandle::default());
    let invalid = temp.0.join("file-not-folder");
    fs::write(&invalid, b"invalid directory").unwrap();
    WhisperModel::Medium
        .start_download(&invalid, &handle)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while handle.snapshot()["downloading"] == true && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let state = handle.snapshot();
    assert_eq!(state["model"], "medium");
    assert_eq!(state["downloading"], false);
    assert!(state["error"].is_string());
}

#[test]
fn cancellation_reaps_child_and_preserves_partial_bytes() {
    let temp = TempDir::new();
    let model = WhisperModel::Tiny;
    let handle = Arc::new(DownloadHandle::default());
    handle.begin(Some(model)).unwrap();
    prepare_dir(&temp.0).unwrap();
    let path = model.partial(&temp.0);
    fs::write(&path, b"partial bytes").unwrap();
    let file = open_regular(&path).unwrap();
    let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
    cancel_download(&handle);
    let result = model.monitor(&mut child, &file, 13, &handle);
    assert!(matches!(result, Err(ModelError::Cancelled)));
    assert!(child.try_wait().unwrap().is_some());
    assert_eq!(fs::read(path).unwrap(), b"partial bytes");
    assert!(!model.path(&temp.0).exists());
}

#[test]
#[ignore = "set VP_TEST_WHISPER to a local official Base file and VP_TEST_PCM to the synthetic meeting.s16le"]
fn finish_and_verify_real_model_end_to_end() {
    use crate::asr::whisper::WhisperEngine;
    let source = PathBuf::from(std::env::var_os("VP_TEST_WHISPER").expect("VP_TEST_WHISPER"));
    let pcm = PathBuf::from(std::env::var_os("VP_TEST_PCM").expect("VP_TEST_PCM"));
    let original = fs::metadata(&source).unwrap();
    let bytes = fs::read(pcm).unwrap();
    assert!(!bytes.is_empty() && bytes.len() % 2 == 0);
    let samples = bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0)
        .collect::<Vec<_>>();
    let temp = TempDir::new();
    let handle = Arc::new(DownloadHandle::default());
    let started = Instant::now();
    let model = import_model(&temp.0, &source, &handle).unwrap();
    let imported = started.elapsed();
    assert_eq!(model, WhisperModel::Base);
    let installed = model.path(&temp.0);
    assert_ne!(fs::metadata(&installed).unwrap().ino(), original.ino());
    assert_eq!(fs::metadata(&source).unwrap().ino(), original.ino());
    assert!(model_ready(&temp.0));
    assert_eq!(handle.snapshot()["progress"]["fraction"], 1.0);
    let load = Instant::now();
    let mut engine = WhisperEngine::load(installed.to_str().unwrap(), "en").unwrap();
    let loaded = load.elapsed();
    assert!(engine.is_multilingual());
    let transcript = engine.transcribe(&samples).unwrap().to_lowercase();
    eprintln!("Base import+verify={imported:?} load={loaded:?} audio={:.3}s inference={:.3}s rtf={:.3} text={transcript:?}",
        engine.audio_seconds_processed, engine.inference_seconds, engine.rtf());
    for keyword in ["meeting", "minutes", "document", "last page"] {
        assert!(transcript.contains(keyword), "missing {keyword}");
    }
    drop(engine);
    fs::write(&installed, b"bad").unwrap();
    assert!(!model_ready(&temp.0));
}
