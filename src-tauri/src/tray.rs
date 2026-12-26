//! Windows notification-area icon. Kept in a separate cfg-gated module so the
//! Android build has no desktop tray code.

use std::sync::atomic::Ordering;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager};

use crate::commands::AppState;
use crate::models::GeneralSettings;

pub const TRAY_ID: &str = "neun-mail-tray";

pub fn create(app: &App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "tray-open", "Открыть NEUN Mail", true, None::<&str>)?;
    let check = MenuItem::with_id(app, "tray-check", "Проверить почту сейчас", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "tray-quit", "Выйти из NEUN Mail", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &check, &separator, &quit])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("NEUN Mail")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-open" => show_main(app),
            "tray-check" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    crate::background::run_once(&app).await;
                });
            }
            "tray-quit" => {
                app.state::<AppState>().quitting.store(true, Ordering::SeqCst);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn apply_settings(app: &AppHandle, settings: &GeneralSettings) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if let Err(error) = tray.set_visible(settings.tray_enabled) {
            eprintln!("tray visibility update failed: {error}");
        }
    }
}
