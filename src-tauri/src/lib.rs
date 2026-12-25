mod commands;
mod db;
mod error;
mod imap;
mod mime;
mod models;
mod secrets;
mod smtp;
mod sync;

use tauri::Manager;

use commands::AppState;
use db::Db;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // Must run after Tauri has initialized the Android NDK context.
            secrets::init_platform_store();
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db = Db::open(&data_dir.join("neun_mail.db"))
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            app.manage(AppState::new(db));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
        ])
        .run(tauri::generate_context!())
        .expect("failed to run NEUN Mail");
}
