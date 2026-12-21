//! A settings-only command. No arbitrary URLs, file paths or authorization requests.
use std::{ffi::c_void, sync::mpsc, time::Duration};

#[derive(serde::Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
#[repr(i32)]
pub enum PermissionKind {
    System = 0,
    Mic = 1,
    Speech = 2,
    Calendar = 3,
}

extern "C" {
    fn ls_open_permission_guide(parent: *mut c_void, kind: i32) -> i32;
}

#[tauri::command(async)]
pub fn open_permission_guide(
    window: tauri::WebviewWindow,
    kind: PermissionKind,
) -> Result<(), String> {
    if window.label() != crate::SETTINGS_LABEL {
        return Err("请在主窗口打开权限设置。".into());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let main = window.clone();
    window
        .run_on_main_thread(move || {
            let opened = main
                .ns_window()
                .is_ok_and(|parent| unsafe { ls_open_permission_guide(parent, kind as i32) == 1 });
            let _ = tx.send(opened);
        })
        .map_err(|e| e.to_string())?;
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Ok(()),
        _ => Err("请手动打开系统设置。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guide_only_accepts_known_permissions() {
        for (key, id) in [("system", 0), ("mic", 1), ("speech", 2), ("calendar", 3)] {
            let kind: PermissionKind = serde_json::from_value(key.into()).unwrap();
            assert_eq!(kind as i32, id);
        }
        for key in [
            "accessibility",
            "screen",
            "file:///Applications",
            "other",
            "",
        ] {
            assert!(serde_json::from_value::<PermissionKind>(key.into()).is_err());
        }
    }
}
