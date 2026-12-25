//! Lightweight in-process inbox polling. It deliberately stays in Rust so a
//! hidden/minimized webview does not stop the timer. This is not push and not a
//! guarantee of execution after Android/iOS suspends or kills the process.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::commands::{load_general_settings, sync_account_locked, AppState};
use crate::models::SyncOptions;

pub const AUTO_SYNC_INTERVAL_SECS: u64 = 60;
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(8);

pub fn start(app: AppHandle) {
    let state = app.state::<AppState>();
    if state.background_running.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        loop {
            let state = app.state::<AppState>();
            let settings = load_general_settings(&state);
            if !settings.background_sync {
                let _ = state.settings_changed.notified().await;
                continue;
            }
            let started = std::time::Instant::now();
            run_once(&app).await;
            let wait = Duration::from_secs(
                u64::from(settings.poll_interval_minutes) * AUTO_SYNC_INTERVAL_SECS,
            )
            .saturating_sub(started.elapsed());
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = state.settings_changed.notified() => {}
            }
        }
    });
}

/// Check only INBOX for every configured account. It skips an account whose
/// sync lock is busy (an explicit sync already covers that work). A successful
/// pass emits a UI event even with zero changes so counters and flags update.
pub async fn run_once(app: &AppHandle) {
    let state = app.state::<AppState>();
    let accounts = match state.db.list_accounts() {
        Ok(accounts) => accounts,
        Err(error) => {
            eprintln!("auto sync: cannot list accounts: {error}");
            return;
        }
    };

    for account in accounts {
        let folders = match state.db.list_folders(account.id) {
            Ok(folders) => folders,
            Err(error) => {
                eprintln!("auto sync: cannot list folders for account {}: {error}", account.id);
                continue;
            }
        };
        // No cached folders yet means the first interactive sync has not
        // completed. Do not turn the initial mailbox import into a notification.
        let Some(inbox) = folders.iter().find(|folder| folder.special_use == "inbox").cloned() else {
            continue;
        };
        let lock = state.account_lock(account.id);
        let Ok(_guard) = lock.try_lock() else {
            continue;
        };
        let options = SyncOptions {
            folder: Some(inbox.name),
            page_size: 40,
            offset: 0,
            force_full: false,
        };
        match sync_account_locked(&state, app, account.id, options).await {
            Ok(outcome) => {
                let _ = app.emit("mail-background-sync", &outcome);
                if let Some(body) = new_mail_notification(outcome.imported) {
                    if load_general_settings(&state).notifications {
                        notify_new_mail(app, body);
                    }
                }
            }
            Err(error) => eprintln!("auto sync: account {} failed: {error}", account.id),
        }
    }
    update_tray_tooltip(app, &state);
}

fn new_mail_notification(imported: u32) -> Option<String> {
    match imported {
        0 => None,
        1 => Some("Пришло новое письмо.".to_string()),
        count => Some(format!("Пришло новых писем: {count}.")),
    }
}

fn notify_new_mail(app: &AppHandle, body: String) {
    // Never put sender addresses, subjects or message bodies on a lock screen.
    if let Err(error) = app.notification().builder().title("NEUN Mail").body(body).show() {
        eprintln!("new mail notification failed: {error}");
    }
}

#[cfg(target_os = "windows")]
fn update_tray_tooltip(app: &AppHandle, state: &AppState) {
    let Ok(accounts) = state.db.list_accounts() else {
        return;
    };
    let mut unread = 0u32;
    for account in accounts {
        if let Ok(folders) = state.db.list_folders(account.id) {
            if let Some(inbox) = folders.iter().find(|folder| folder.special_use == "inbox") {
                unread = unread.saturating_add(inbox.unread_count);
            }
        }
    }
    if let Some(tray) = app.tray_by_id(crate::tray::TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("NEUN Mail — непрочитанных во «Входящих»: {unread}")));
    }
}

#[cfg(not(target_os = "windows"))]
fn update_tray_tooltip(_app: &AppHandle, _state: &AppState) {}

#[cfg(test)]
mod tests {
    use super::new_mail_notification;

    #[test]
    fn only_newly_imported_messages_create_private_notifications() {
        assert_eq!(new_mail_notification(0), None);
        assert_eq!(new_mail_notification(1).as_deref(), Some("Пришло новое письмо."));
        let many = new_mail_notification(3).unwrap();
        assert_eq!(many, "Пришло новых писем: 3.");
        assert!(!many.contains('@'));
    }
}
