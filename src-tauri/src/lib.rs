//! Live Subtitles — macOS 实时字幕翻译。
//!
//! T01 窗口骨架：托盘常驻 + 悬浮字幕窗（overlay）+ 设置窗（settings，按需）。
//! T02 音频捕获层（audio/：Process Tap 主链路 + mic + SCK 兜底占位 + rubato 重采样）。
//! T02.5 系统 ASR 桥接（swift/ + asr/），T03 内置翻译（translate/）。

// audio/asr/pipeline/events/translate/history 对外可见（tests/ 集成测试冒烟用）；commands/state 进程内使用
pub mod asr;
pub mod audio;
pub mod events;
pub mod history;
pub mod pipeline;
pub mod smoke;
pub mod translate;
mod commands;
mod state;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, WindowEvent,
};

const OVERLAY_LABEL: &str = "overlay";
const SETTINGS_LABEL: &str = "settings";

/// 全局快捷键：显示/隐藏悬浮窗（架构 T01 验收：任意前台应用中生效）
/// 字面量保留供文档/日志对齐（注册处用 Shortcut 结构体构造）
#[allow(dead_code)]
const TOGGLE_SHORTCUT: &str = "CmdOrControl+Shift+L";

pub fn run() {
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState};

    // P0 自测量 harness（Run #15）：env 门控分流——.app 产物内跑真实链路测量
    // （C-1 授权检查 + C-2 <1s partial + D-1 译文回填）；不进 Builder，无头退出
    if smoke::measure::should_run() {
        smoke::measure::run_measure_and_exit();
    }

    // 全局快捷键 Cmd+Shift+L：任意前台应用中显隐悬浮窗（插件只注册一次，handler 在此定义）
    let shortcut = Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyL);
    let shortcut_clone = shortcut;

    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, _s, event| {
                    if event.state == ShortcutState::Pressed {
                        toggle_overlay(app);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::show_overlay,
            commands::hide_overlay,
            commands::open_settings,
            commands::app_version,
            commands::window_info,
            commands::start_capture,
            commands::stop_capture,
            commands::set_audio_source,
            commands::capture_status,
            commands::asr_status,
            commands::request_speech_authorization,
            commands::asr_locales,
            commands::set_asr_language,
            commands::set_asr_mode,
            commands::set_translation_enabled,
            commands::set_translate_engine,
            commands::set_target_lang,
            commands::probe_ollama,
            commands::cloud_config,
            commands::probe_cloud,
            commands::translation_status,
            commands::whisper_model_status,
            commands::whisper_model_download,
            commands::whisper_model_cancel,
            commands::history_recent,
            commands::history_export_txt,
            commands::history_clear,
        ])
        .manage(state::AppState::new())
        .setup(move |app| {
            // T05：setup 期注入历史库（app data dir 下 history.db；失败降级无历史）
            if let Some(s) = app.try_state::<state::AppState>() {
                *s.history.lock().unwrap_or_else(|e| e.into_inner()) = open_history(app);
            }
            // 托盘菜单：显示/隐藏字幕、打开设置、退出
            let toggle = MenuItem::with_id(app, "toggle", "显示/隐藏字幕", true, None::<&str>)?;
            let settings = MenuItem::with_id(app, "settings", "打开设置…", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出 Live Subtitles", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle, &settings, &quit])?;

            let _tray = TrayIconBuilder::with_id("main-tray")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "toggle" => toggle_overlay(app),
                    "settings" => open_settings_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_overlay(tray.app_handle());
                    }
                })
                .build(app)?;

            // 注册全局快捷键（插件与 handler 已在 Builder 链注册，这里只登记快捷键本身）
            use tauri_plugin_global_shortcut::GlobalShortcutExt;
            app.global_shortcut().register(shortcut_clone)?;

            // overlay 初始居中偏下，避免遮挡
            if let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) {
                let _ = overlay.set_position(tauri::PhysicalPosition::new(320, 760));
            }

            tracing_setup();
            Ok(())
        })
        .on_window_event(|window, event| {
            // overlay 点关闭 = 隐藏（托盘常驻）；settings 点关闭 = 隐藏
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// tracing 极简初始化（T02 起接 env_logger 式过滤，方便 PCM 流日志验收）
fn tracing_setup() {
    // log crate facade → eprintln（release 静默；debug 走 stderr）
    // 后续任务换 tracing-subscriber 结构化日志
}

/// 历史库构造（T05）：app data dir 下 history.db，打开失败降级无历史
/// （字幕流零影响，设置页面板如实提示）。
fn open_history(app: &tauri::App) -> Option<std::sync::Arc<history::HistoryDb>> {
    use tauri::Manager;
    let path = app
        .path()
        .app_data_dir()
        .ok()?
        .join("history.db");
    match history::db::HistoryDb::open(&path) {
        Ok(db) => {
            log::info!("history db ready: {}", path.display());
            Some(std::sync::Arc::new(db))
        }
        Err(e) => {
            log::warn!("history db unavailable (degraded): {e}");
            None
        }
    }
}

/// 显隐悬浮窗（托盘菜单 / 左键托盘 / 全局快捷键共用）
fn toggle_overlay(app: &tauri::AppHandle) {
    if let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) {
        if overlay.is_visible().unwrap_or(false) {
            let _ = overlay.hide();
        } else {
            let _ = overlay.show();
            // 不抢焦点：show 后不 set_focus（悬浮窗 focus:false）
        }
    }
}

/// 打开（或显示已存在的）设置窗
fn open_settings_window(app: &tauri::AppHandle) {
    if let Some(settings) = app.get_webview_window(SETTINGS_LABEL) {
        let _ = settings.show();
        let _ = settings.set_focus();
    }
}
