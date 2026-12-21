//! Only the native window animation belongs here. The webviews keep ownership
//! of the live session and agree on the exact line before taking snapshots.
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

static COMPACT: AtomicBool = AtomicBool::new(false);
static MOVING: AtomicBool = AtomicBool::new(false);

pub fn request_expand(app: &AppHandle) -> bool {
    COMPACT.load(Ordering::Acquire) && app.emit_to("settings", "caption-expand", ()).is_ok()
}

#[cfg(target_os = "macos")]
fn animate(app: &AppHandle, collapse: bool, rect: [f64; 4]) -> Result<i32, String> {
    use std::{
        ffi::c_void,
        sync::mpsc::{sync_channel, SyncSender},
        time::Duration,
    };
    extern "C" {
        fn ls_caption_transition(
            main: *mut c_void,
            floating: *mut c_void,
            collapse: i32,
            x: f64,
            y: f64,
            width: f64,
            height: f64,
            context: *mut c_void,
            callback: extern "C" fn(*mut c_void, i32),
        );
    }
    extern "C" fn complete(context: *mut c_void, code: i32) {
        // Swift retains this pointer until its single completion (including timeout).
        let tx = unsafe { Box::from_raw(context.cast::<SyncSender<i32>>()) };
        let _ = tx.send(code);
    }
    let main = app.get_webview_window("settings").ok_or("找不到主窗口")?;
    let overlay = app.get_webview_window("overlay").ok_or("找不到字幕窗口")?;
    let (tx, rx) = sync_channel::<i32>(1);
    app.run_on_main_thread(move || {
        if let (Ok(m), Ok(o)) = (main.ns_window(), overlay.ns_window()) {
            let [x, y, w, h] = rect;
            unsafe {
                ls_caption_transition(
                    m,
                    o,
                    collapse.into(),
                    x,
                    y,
                    w,
                    h,
                    Box::into_raw(Box::new(tx)).cast(),
                    complete,
                )
            }
        }
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| "字幕窗口没有响应".to_owned())
}

#[tauri::command]
pub async fn caption_transition(
    app: AppHandle,
    collapse: bool,
    rect: [f64; 4],
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if MOVING.swap(true, Ordering::AcqRel) {
            return Err("窗口正在切换".into());
        }
        let result = (|| {
            #[cfg(target_os = "macos")]
            let completed = matches!(animate(&app,collapse,rect), Ok(code) if code>=0);
            #[cfg(not(target_os = "macos"))]
            let completed = false;
            if !completed {
                let main = app.get_webview_window("settings").ok_or("找不到主窗口")?;
                let float = app.get_webview_window("overlay").ok_or("找不到字幕窗口")?;
                let (show, hide) = if collapse {
                    (float, main)
                } else {
                    (main, float)
                };
                show.show().map_err(|e| e.to_string())?;
                hide.hide().map_err(|e| e.to_string())?;
                if !collapse {
                    let _ = show.set_focus();
                }
            }
            COMPACT.store(collapse, Ordering::Release);
            let _ = app.emit("overlay-visibility", collapse);
            Ok(())
        })();
        MOVING.store(false, Ordering::Release);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}
