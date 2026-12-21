use crate::asr::{
    service::{valid_model, AudioService},
    whisper_model::{self, WhisperModel},
    AsrMode,
};
use crate::state::AppState;
use crate::translate::ollama;
use std::{
    ffi::{c_char, c_void, CStr},
    path::PathBuf,
    sync::{mpsc, Arc},
};
use tauri::{Manager, State, WebviewWindow};

#[tauri::command(async)]
pub fn ollama_models() -> Result<Vec<String>, String> {
    ollama::installed_models().map_err(|e| e.user_hint())
}

pub fn model_name(value: Option<String>, default: &str) -> Result<String, String> {
    let name = value.as_deref().unwrap_or(default).trim();
    if !valid_model(name) {
        return Err("请检查模型名称。".into());
    }
    Ok(name.to_owned())
}

#[tauri::command(async)]
pub fn enable_audio_service(
    window: WebviewWindow,
    state: State<'_, AppState>,
    endpoint: String,
    model: String,
    key: String,
    confirmed: bool,
) -> Result<serde_json::Value, String> {
    if window.label() != crate::SETTINGS_LABEL || !confirmed {
        return Err("请先确认发送音频的目标地址。".into());
    }
    let _guard = state.settings_guard()?;
    if state.is_running() {
        return Err("请先停止字幕。".into());
    }
    let config = Arc::new(AudioService::new(&endpoint, &model, &key)?);
    let info = serde_json::json!({"id":config.id,"endpoint":config.endpoint,"model":config.model});
    *state
        .audio_service
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(config);
    state.set_asr_mode(AsrMode::Service);
    Ok(info)
}

extern "C" {
    fn ls_pick_whisper_file(
        parent: *mut c_void,
        context: *mut c_void,
        reply: extern "C" fn(*mut c_void, *const c_char),
    );
}

type Reply = mpsc::SyncSender<Option<PathBuf>>;
extern "C" fn picked(context: *mut c_void, path: *const c_char) {
    // NSOpenPanel replies once (including Cancel). Copy before the Swift callback ends.
    let sender = unsafe { Box::from_raw(context.cast::<Reply>()) };
    let value = if path.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(path) }
            .to_str()
            .ok()
            .map(PathBuf::from)
    };
    let _ = sender.send(value);
}

#[tauri::command]
pub async fn whisper_model_import(window: WebviewWindow) -> Result<Option<WhisperModel>, String> {
    if window.label() != crate::SETTINGS_LABEL {
        return Err("请从主窗口导入模型。".into());
    }
    let root = window.path().app_data_dir().map_err(|e| e.to_string())?;
    let handle = window.state::<AppState>().whisper_download_arc();
    let (tx, rx) = mpsc::sync_channel::<Option<PathBuf>>(1);
    let main = window.clone();
    window
        .run_on_main_thread(move || {
            if let Ok(parent) = main.ns_window() {
                unsafe { ls_pick_whisper_file(parent, Box::into_raw(Box::new(tx)).cast(), picked) }
            }
        })
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        match rx.recv().map_err(|_| "无法打开文件选择窗口。")? {
            None => Ok(None),
            Some(path) => whisper_model::import_model(&root, &path, &handle)
                .map(Some)
                .map_err(|e| e.user_hint()),
        }
    })
    .await
    .map_err(|_| "导入线程退出，请重试。".to_string())?
}
