mod background;
mod commands;
mod db;
mod error;
mod imap;
#[cfg(target_os = "windows")]
mod mcp;
mod mime;
mod models;
mod secrets;
mod smtp;
mod sync;

use std::sync::atomic::Ordering;

use tauri::Manager;

use commands::AppState;
use db::Db;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // Must run after Tauri has initialized the Android NDK context.
            secrets::init_platform_store();
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db = Db::open(&data_dir.join("neun_mail.db"))
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            app.manage(AppState::new(db));
            #[cfg(target_os = "windows")]
            {
                tray::create(app)?;
                let settings = commands::load_general_settings(&app.state::<AppState>());
                tray::apply_settings(app.handle(), &settings);
                if let Err(error) = mcp::start(app.handle().clone()) {
                    eprintln!("[mcp] failed to start local bridge: {error}");
                }
            }
            background::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(target_os = "windows")]
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let app = window.app_handle();
                    let state = app.state::<AppState>();
                    if !state.quitting.load(Ordering::SeqCst)
                        && commands::load_general_settings(&state).close_to_tray
                    {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
            #[cfg(not(desktop))]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::request_notification_permission,
            commands::get_general_settings,
            commands::save_general_settings,
            commands::confirm_action,
            commands::list_accounts,
            commands::save_account,
            commands::delete_account,
            commands::test_connection,
            commands::list_folders,
            commands::list_messages,
            commands::sync_mail,
            commands::get_message,
            commands::set_flags,
            commands::move_message,
            commands::delete_message,
            commands::pick_attachments,
            commands::save_attachment,
            commands::open_attachment,
            commands::open_url,
            commands::compose_start,
            commands::list_drafts,
            commands::save_draft,
            commands::delete_draft,
            commands::send_mail,
            commands::mcp_pending_approvals,
            commands::mcp_decide_approval,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run NEUN Mail");
}

#[cfg(target_os = "windows")]
mod tray;

#[cfg(target_os = "windows")]
pub fn run_mcp_stdio() -> i32 {
    mcp::run_stdio()
}
