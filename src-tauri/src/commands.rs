use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::{DialogExt, FilePath, MessageDialogButtons};
use tauri_plugin_fs::{FsExt, OpenOptions as FsOpenOptions};
use tauri_plugin_opener::OpenerExt;

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::imap::ImapClient;
use crate::mime::{format_address, format_addresses, safe_attachment_name};
use crate::models::{
    Account, AccountInput, ActionOutcome, ComposeDraft, ConnectionReport, DraftAttachment,
    Folder, GeneralSettings, MessageDetail, MessagePage, SendRequest, SendResult, SettingsSnapshot,
    SyncOptions, SyncOutcome,
};
use crate::secrets;
use crate::smtp;
use crate::sync::{retry_async, MailSource};

const OPERATION_TIMEOUT: Duration = Duration::from_secs(100);

pub struct AppState {
    pub db: Db,
    account_locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    pub background_running: std::sync::atomic::AtomicBool,
    pub quitting: std::sync::atomic::AtomicBool,
    pub settings_changed: tokio::sync::Notify,
    #[cfg(target_os = "windows")]
    pub mcp: crate::mcp::McpState,
}

impl AppState {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            account_locks: Mutex::new(HashMap::new()),
            background_running: std::sync::atomic::AtomicBool::new(false),
            quitting: std::sync::atomic::AtomicBool::new(false),
            settings_changed: tokio::sync::Notify::new(),
            #[cfg(target_os = "windows")]
            mcp: crate::mcp::McpState::new(),
        }
    }

    pub fn account_lock(&self, account_id: i64) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.account_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks
            .entry(account_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
}

pub type CmdResult<T> = Result<T, String>;

#[cfg(target_os = "windows")]
#[tauri::command]
pub fn mcp_pending_approvals(state: State<'_, AppState>) -> Vec<crate::mcp::ApprovalView> {
    crate::mcp::mcp_pending_approvals(state)
}

#[cfg(target_os = "windows")]
#[tauri::command]
pub async fn mcp_decide_approval(
    id: String,
    approve: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<crate::mcp::ApprovalStatus> {
    crate::mcp::mcp_decide_approval(id, approve, app, state).await
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn mcp_pending_approvals() -> Vec<serde_json::Value> {
    Vec::new()
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn mcp_decide_approval(id: String, approve: bool) -> CmdResult<serde_json::Value> {
    let _ = (id, approve);
    Err("MCP доступен только в Windows-версии NEUN Mail.".into())
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Asynchronous native confirmation dialog. `window.confirm` is overridden by
/// tauri-plugin-dialog with an async function, so it cannot be read as a
/// synchronous bool from WASM. Keep confirmations going through the same
/// dialog plugin, but let the backend await the user's choice.
#[tauri::command]
pub async fn confirm_action(message: String, app: AppHandle) -> CmdResult<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(message)
        .title("NEUN Mail")
        .buttons(MessageDialogButtons::OkCancel)
        .show(move |accepted| {
            let _ = tx.send(accepted);
        });
    rx.await.map_err(|_| "Диалог подтверждения был закрыт.".to_string())
}

fn normalize_account_input(mut input: AccountInput) -> AppResult<AccountInput> {
    input.name = input.name.trim().to_string();
    input.email = input.email.trim().to_string();
    input.imap_host = input.imap_host.trim().to_string();
    input.smtp_host = input.smtp_host.trim().to_string();
    input.username = input.username.trim().to_string();
    if input.name.is_empty() {
        input.name = input.email.clone();
    }
    if input.email.is_empty() || input.username.is_empty() {
        return Err(AppError::msg("Укажите адрес почты и логин."));
    }
    if !input.email.contains('@') || !input.email.rsplit_once('@').map(|(_, d)| d.contains('.')).unwrap_or(false) {
        return Err(AppError::msg("Адрес почты должен иметь вид name@example.com."));
    }
    if input.imap_host.is_empty() || input.smtp_host.is_empty() {
        return Err(AppError::msg("Укажите адреса IMAP- и SMTP-серверов."));
    }
    if input.imap_host.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\')
        || input.smtp_host.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\')
    {
        return Err(AppError::msg("Адрес сервера не должен содержать пробелы, схему или путь."));
    }
    if input.imap_security != "tls" && input.imap_security != "starttls" {
        return Err(AppError::msg("Для IMAP доступны только TLS и STARTTLS."));
    }
    if input.smtp_security != "tls" && input.smtp_security != "starttls" {
        return Err(AppError::msg("Для SMTP доступны только TLS и STARTTLS."));
    }
    if input.imap_port == 0 || input.smtp_port == 0 {
        return Err(AppError::msg("Порт должен быть в диапазоне 1–65535."));
    }
    Ok(input)
}

fn account_from_input(input: &AccountInput) -> Account {
    Account {
        id: input.id.unwrap_or(0),
        name: input.name.clone(),
        email: input.email.clone(),
        imap_host: input.imap_host.clone(),
        imap_port: input.imap_port,
        imap_security: input.imap_security.clone(),
        smtp_host: input.smtp_host.clone(),
        smtp_port: input.smtp_port,
        smtp_security: input.smtp_security.clone(),
        username: input.username.clone(),
        created_at: 0,
        updated_at: 0,
    }
}

async fn password_for_input(input: &AccountInput) -> AppResult<String> {
    if let Some(password) = input.password.as_ref().filter(|p| !p.is_empty()) {
        return Ok(password.clone());
    }
    let id = input
        .id
        .ok_or_else(|| AppError::msg("Для нового аккаунта укажите пароль приложения."))?;
    secrets::load_password_async(id).await
}

#[tauri::command]
pub fn list_accounts(state: State<'_, AppState>) -> CmdResult<Vec<Account>> {
    state.db.list_accounts().map_err(err)
}

#[tauri::command]
pub async fn save_account(input: AccountInput, state: State<'_, AppState>) -> CmdResult<Account> {
    let input = normalize_account_input(input).map_err(err)?;
    let now = chrono::Utc::now().timestamp();
    let id = if let Some(id) = input.id {
        state.db.get_account(id).map_err(err)?;
        if let Some(password) = input.password.as_ref().filter(|p| !p.is_empty()) {
            secrets::save_password_async(id, password.clone()).await.map_err(err)?;
        }
        state
            .db
            .update_account(
                id,
                &input.name,
                &input.email,
                &input.imap_host,
                input.imap_port,
                &input.imap_security,
                &input.smtp_host,
                input.smtp_port,
                &input.smtp_security,
                &input.username,
                now,
            )
            .map_err(err)?;
        id
    } else {
        let password = input
            .password
            .as_ref()
            .filter(|p| !p.is_empty())
            .ok_or_else(|| "Укажите пароль приложения для новой учётной записи.".to_string())?;
        let id = state
            .db
            .insert_account(
                &input.name,
                &input.email,
                &input.imap_host,
                input.imap_port,
                &input.imap_security,
                &input.smtp_host,
                input.smtp_port,
                &input.smtp_security,
                &input.username,
                now,
            )
            .map_err(err)?;
        if let Err(error) = secrets::save_password_async(id, password.clone()).await {
            // A database row without a usable password would be misleading.
            let _ = state.db.delete_account(id);
            return Err(error.to_string());
        }
        id
    };
    state.db.get_account(id).map_err(err)
}

#[tauri::command]
pub async fn delete_account(account_id: i64, state: State<'_, AppState>) -> CmdResult<()> {
    state.db.delete_account(account_id).map_err(err)?;
    secrets::delete_password_async(account_id).await;
    Ok(())
}

#[tauri::command]
pub async fn test_connection(
    input: AccountInput,
    state: State<'_, AppState>,
) -> CmdResult<ConnectionReport> {
    let input = normalize_account_input(input).map_err(err)?;
    let password = password_for_input(&input).await.map_err(err)?;
    let account = account_from_input(&input);

    let imap_result = match tokio::time::timeout(OPERATION_TIMEOUT, async {
        let mut client = ImapClient::connect(&account, &password).await?;
        let result = client.test().await;
        client.logout().await;
        result
    })
    .await
    {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err("IMAP-сервер не ответил вовремя.".to_string()),
    };
    let smtp_result = match tokio::time::timeout(OPERATION_TIMEOUT, smtp::test_smtp(&account, &password)).await {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err("SMTP-сервер не ответил вовремя.".to_string()),
    };
    Ok(ConnectionReport {
        ok: imap_result.is_ok() && smtp_result.is_ok(),
        imap_ok: imap_result.is_ok(),
        smtp_ok: smtp_result.is_ok(),
        imap_message: imap_result.err().unwrap_or_else(|| "IMAP: вход и доступ к INBOX подтверждены.".into()),
        smtp_message: smtp_result.err().unwrap_or_else(|| "SMTP: соединение и вход подтверждены.".into()),
    })
}

#[tauri::command]
pub fn list_folders(account_id: i64, state: State<'_, AppState>) -> CmdResult<Vec<Folder>> {
    state.db.list_folders(account_id).map_err(err)
}

#[tauri::command]
pub fn list_messages(
    account_id: i64,
    folder: String,
    offset: u32,
    limit: u32,
    search: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<MessagePage> {
    let (messages, total) = state
        .db
        .list_messages(account_id, &folder, offset, limit.clamp(1, 1000), search.as_deref())
        .map_err(err)?;
    Ok(MessagePage { messages, total })
}

#[tauri::command]
pub async fn sync_mail(
    account_id: i64,
    options: Option<SyncOptions>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> CmdResult<SyncOutcome> {
    let options = options.unwrap_or_default();
    let result = sync_account_inner(&state, &app, account_id, options).await.map_err(err)?;
    Ok(result)
}

pub async fn sync_account_inner(
    state: &AppState,
    app: &AppHandle,
    account_id: i64,
    options: SyncOptions,
) -> AppResult<SyncOutcome> {
    let lock = state.account_lock(account_id);
    let _guard = lock.lock().await;
    sync_account_locked(state, app, account_id, options).await
}

/// Performs a sync while the caller already owns `account_lock(account_id)`.
/// The background poller uses `try_lock` so it skips a mailbox that is already
/// being synchronized instead of queueing a redundant network pass.
pub async fn sync_account_locked(
    state: &AppState,
    app: &AppHandle,
    account_id: i64,
    options: SyncOptions,
) -> AppResult<SyncOutcome> {
    let account = state.db.get_account(account_id)?;
    let password = secrets::load_password_async(account_id).await?;
    let db = state.db.clone();
    let account_clone = account.clone();
    let options_clone = options.clone();
    let outcome = tokio::time::timeout(
        Duration::from_secs(300),
        retry_async(
            || async {
                let mut client = ImapClient::connect(&account_clone, &password).await?;
                let result = crate::sync::sync_account(&mut client, &db, account_id, &options_clone).await;
                client.logout().await;
                result
            },
            &[1500, 3500],
        ),
    )
    .await
    .map_err(|_| AppError::network("Синхронизация не завершилась за 5 минут. Проверьте соединение и повторите."))??;
    let _ = app.emit("mail-sync", &outcome);
    Ok(outcome)
}

/// Requests notification permission on Android (a no-op "granted" on desktop).
/// Called after an account exists, never during the onboarding form.
#[tauri::command]
pub async fn request_notification_permission(app: AppHandle) -> CmdResult<bool> {
    use tauri_plugin_notification::{NotificationExt, PermissionState};
    let notification = app.notification();
    let current = notification.permission_state().map_err(err)?;
    let state = if matches!(current, PermissionState::Granted) {
        current
    } else {
        notification.request_permission().map_err(err)?
    };
    Ok(matches!(state, PermissionState::Granted))
}

const GENERAL_SETTINGS_KEY: &str = "general";

pub fn load_general_settings(state: &AppState) -> GeneralSettings {
    state
        .db
        .setting(GENERAL_SETTINGS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<GeneralSettings>(&raw).ok())
        .unwrap_or_default()
        .sanitized()
}

#[tauri::command]
pub fn get_general_settings(state: State<'_, AppState>) -> CmdResult<SettingsSnapshot> {
    Ok(SettingsSnapshot {
        settings: load_general_settings(&state),
        supports_tray: cfg!(target_os = "windows"),
    })
}

#[tauri::command]
pub async fn save_general_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: GeneralSettings,
) -> CmdResult<SettingsSnapshot> {
    let settings = settings.sanitized();
    let raw = serde_json::to_string(&settings).map_err(err)?;
    state
        .db
        .set_setting(GENERAL_SETTINGS_KEY, &raw)
        .map_err(err)?;
    #[cfg(target_os = "windows")]
    crate::tray::apply_settings(&app, &settings);
    #[cfg(not(target_os = "windows"))]
    let _ = &app;
    state.settings_changed.notify_one();
    Ok(SettingsSnapshot {
        settings,
        supports_tray: cfg!(target_os = "windows"),
    })
}

#[tauri::command]
pub fn get_message(
    id: i64,
    allow_remote_images: bool,
    state: State<'_, AppState>,
) -> CmdResult<MessageDetail> {
    state.db.get_message_detail(id, allow_remote_images).map_err(err)
}

#[tauri::command]
pub async fn set_flags(
    id: i64,
    read: Option<bool>,
    starred: Option<bool>,
    state: State<'_, AppState>,
) -> CmdResult<ActionOutcome> {
    execute_set_flags(state.inner(), id, read, starred).await
}

pub async fn execute_set_flags(
    state: &AppState,
    id: i64,
    read: Option<bool>,
    starred: Option<bool>,
) -> CmdResult<ActionOutcome> {
    let before = state.db.get_message_detail(id, false).map_err(err)?.message;
    let account = state.db.get_account(before.account_id).map_err(err)?;
    let password = secrets::load_password_async(account.id).await.map_err(err)?;
    let lock = state.account_lock(account.id);
    let _guard = lock.lock().await;
    let mut client = ImapClient::connect(&account, &password).await.map_err(err)?;
    client.select_folder(&before.folder).await.map_err(err)?;
    let mut result = Ok(());
    if let Some(value) = read {
        result = client.set_read(before.uid, value).await;
    }
    if result.is_ok() {
        if let Some(value) = starred {
            result = client.set_starred(before.uid, value).await;
        }
    }
    client.logout().await;
    if let Err(error) = result {
        // The server did not accept the change: undo the optimistic local state
        // so the cache continues to reflect the mailbox.
        let _ = state.db.set_flag_local(id, Some(before.is_read), Some(before.is_starred));
        return Err(format!(
            "{error}. Изменение не применено к серверу; обновите список писем."
        ));
    }
    state.db.set_flag_local(id, read, starred).map_err(err)?;
    Ok(ActionOutcome {
        ok: true,
        pending: false,
        message: "Изменение сохранено на сервере.".into(),
    })
}

async fn delete_local_after_remote(state: &AppState, id: i64, moved_to: Option<&str>) -> AppResult<()> {
    state.db.delete_message_local(id, moved_to)?;
    Ok(())
}

#[tauri::command]
pub async fn move_message(
    id: i64,
    target_folder: String,
    state: State<'_, AppState>,
) -> CmdResult<ActionOutcome> {
    execute_move_message(state.inner(), id, target_folder).await
}

pub async fn execute_move_message(
    state: &AppState,
    id: i64,
    target_folder: String,
) -> CmdResult<ActionOutcome> {
    let before = state.db.get_message_detail(id, false).map_err(err)?;
    if before.message.folder == target_folder {
        return Ok(ActionOutcome { ok: true, pending: false, message: "Письмо уже в этой папке.".into() });
    }
    let account = state.db.get_account(before.message.account_id).map_err(err)?;
    let password = secrets::load_password_async(account.id).await.map_err(err)?;
    let lock = state.account_lock(account.id);
    let _guard = lock.lock().await;
    let mut client = ImapClient::connect(&account, &password).await.map_err(err)?;
    client.select_folder(&before.message.folder).await.map_err(err)?;
    let result = client.move_message(before.message.uid, &target_folder).await;
    client.logout().await;
    result.map_err(err)?;
    delete_local_after_remote(&state, id, Some(&target_folder)).await.map_err(err)?;
    Ok(ActionOutcome { ok: true, pending: false, message: "Письмо перемещено.".into() })
}

#[tauri::command]
pub async fn delete_message(id: i64, state: State<'_, AppState>) -> CmdResult<ActionOutcome> {
    execute_delete_message(state.inner(), id).await
}

pub async fn execute_delete_message(state: &AppState, id: i64) -> CmdResult<ActionOutcome> {
    let before = state.db.get_message_detail(id, false).map_err(err)?;
    let account_id = before.message.account_id;
    let folders = state.db.list_folders(account_id).map_err(err)?;
    let trash = folders
        .iter()
        .find(|f| f.special_use == "trash")
        .map(|f| f.name.clone());
    let source_is_trash = before.message.folder == trash.clone().unwrap_or_default();
    let target = if source_is_trash { None } else { trash };
    let account = state.db.get_account(account_id).map_err(err)?;
    let password = secrets::load_password_async(account_id).await.map_err(err)?;
    let lock = state.account_lock(account_id);
    let _guard = lock.lock().await;
    let mut client = ImapClient::connect(&account, &password).await.map_err(err)?;
    client.select_folder(&before.message.folder).await.map_err(err)?;
    let result = if let Some(target) = &target {
        client.move_message(before.message.uid, target).await
    } else {
        client.delete_message(before.message.uid).await
    };
    client.logout().await;
    result.map_err(err)?;
    delete_local_after_remote(&state, id, target.as_deref()).await.map_err(err)?;
    Ok(ActionOutcome {
        ok: true,
        pending: false,
        message: if target.is_some() {
            "Письмо перемещено в корзину.".into()
        } else {
            "Письмо удалено.".into()
        },
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn display_name_of_path(path: &FilePath) -> String {
    match path {
        FilePath::Path(value) => value.file_name().and_then(|n| n.to_str()).unwrap_or("attachment.bin").to_string(),
        FilePath::Url(url) => {
            for (key, value) in url.query_pairs() {
                if key == "display" || key == "file" {
                    return value.into_owned();
                }
            }
            let segment = url.path_segments().and_then(|mut segments| segments.next_back()).unwrap_or("");
            let decoded = percent_decode(segment);
            decoded
                .rsplit(['/', '\\', ':'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("attachment.bin")
                .to_string()
        }
    }
}

fn attachment_cache_dir(app: &AppHandle) -> AppResult<PathBuf> {
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| AppError::msg(format!("Не удалось определить каталог кэша: {e}")))?
        .join("attachments");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[tauri::command]
pub async fn pick_attachments(app: AppHandle) -> CmdResult<Vec<DraftAttachment>> {
    pick_attachments_inner(app).await.map_err(err)
}

async fn pick_attachments_inner(app: AppHandle) -> AppResult<Vec<DraftAttachment>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Прикрепить файлы")
        .pick_files(move |files| {
            let _ = tx.send(files);
        });
    let chosen = rx
        .await
        .map_err(|_| AppError::msg("Диалог выбора файла был закрыт."))?;
    let files = chosen.unwrap_or_default();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let dir = attachment_cache_dir(&app)?;
    let mut out = Vec::new();
    for file in files {
        let name = safe_attachment_name(&display_name_of_path(&file), "attachment.bin");
        let data = app
            .fs()
            .read(file)
            .map_err(|e| AppError::msg(format!("Не удалось прочитать «{name}»: {e}")))?;
        if data.len() > smtp::MAX_ATTACHMENT_BYTES {
            return Err(AppError::msg(format!("Файл «{name}» больше 25 МБ.")));
        }
        let destination = dir.join(format!("{}-{}", uuid::Uuid::new_v4(), name));
        std::fs::write(&destination, &data)?;
        out.push(DraftAttachment {
            name,
            size: data.len() as i64,
            path: Some(destination.to_string_lossy().to_string()),
            attachment_id: None,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn save_attachment(id: i64, app: AppHandle, state: State<'_, AppState>) -> CmdResult<ActionOutcome> {
    save_attachment_inner(id, app, state.db.clone()).await.map_err(err)
}

async fn save_attachment_inner(id: i64, app: AppHandle, db: Db) -> AppResult<ActionOutcome> {
    let (meta, data) = db.attachment_meta_and_data(id)?;
    let name = safe_attachment_name(&meta.name, "attachment.bin");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog_name = name.clone();
    app.dialog()
        .file()
        .set_title("Сохранить вложение")
        .set_file_name(dialog_name)
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let chosen = rx.await.map_err(|_| AppError::msg("Диалог сохранения был закрыт."))?;
    let Some(path) = chosen else {
        return Ok(ActionOutcome { ok: false, pending: false, message: "Сохранение отменено.".into() });
    };
    let mut options = FsOpenOptions::new();
    options.write(true).create(true).truncate(true);
    let mut writer = app
        .fs()
        .open(path, options)
        .map_err(|e| AppError::msg(format!("Не удалось открыть файл для записи: {e}")))?;
    writer
        .write_all(&data)
        .map_err(|e| AppError::msg(format!("Не удалось записать файл: {e}")))?;
    writer.flush()?;
    Ok(ActionOutcome { ok: true, pending: false, message: format!("Сохранено: {name}") })
}

#[tauri::command]
pub async fn open_attachment(id: i64, app: AppHandle, state: State<'_, AppState>) -> CmdResult<ActionOutcome> {
    let (meta, data) = state.db.attachment_meta_and_data(id).map_err(err)?;
    let name = safe_attachment_name(&meta.name, "attachment.bin");
    let dir = attachment_cache_dir(&app).map_err(err)?;
    let path = dir.join(format!("{}-{}", uuid::Uuid::new_v4(), name));
    std::fs::write(&path, &data).map_err(err)?;
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| format!("Не удалось открыть вложение: {e}"))?;
    Ok(ActionOutcome { ok: true, pending: false, message: "Вложение открыто во внешнем приложении.".into() })
}

#[tauri::command]
pub async fn open_url(url: String, app: AppHandle) -> CmdResult<()> {
    let parsed = url::Url::parse(&url).map_err(|_| "Некорректная ссылка.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
        return Err("Можно открывать только http(s)- и mailto-ссылки.".into());
    }
    app.opener()
        .open_url(parsed.to_string(), None::<String>)
        .map_err(|e| format!("Не удалось открыть ссылку: {e}"))
}

#[tauri::command]
pub fn compose_start(
    kind: String,
    message_id: Option<i64>,
    account_id: Option<i64>,
    state: State<'_, AppState>,
) -> CmdResult<ComposeDraft> {
    compose_start_inner(&state.db, &kind, message_id, account_id).map_err(err)
}

fn compose_start_inner(
    db: &Db,
    kind: &str,
    message_id: Option<i64>,
    account_id: Option<i64>,
) -> AppResult<ComposeDraft> {
    match kind {
        "new" => {
            let account_id = account_id.ok_or_else(|| AppError::msg("Не выбран аккаунт."))?;
            db.get_account(account_id)?;
            Ok(ComposeDraft { account_id, ..Default::default() })
        }
        "reply" | "reply_all" | "forward" => {
            let message_id = message_id.ok_or_else(|| AppError::msg("Не выбрано письмо."))?;
            let detail = db.message_for_reply(message_id)?;
            let account = db.get_account(detail.message.account_id)?;
            Ok(build_draft_from_message(&detail, &account, kind))
        }
        _ => Err(AppError::msg("Неизвестный тип письма.")),
    }
}

fn prefix_subject(subject: &str, prefix: &str) -> String {
    let trimmed = subject.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with(&format!("{}:", prefix.to_ascii_lowercase())) {
        trimmed.to_string()
    } else if trimmed.is_empty() {
        format!("{prefix}:")
    } else {
        format!("{prefix}: {trimmed}")
    }
}

fn build_draft_from_message(detail: &MessageDetail, account: &Account, kind: &str) -> ComposeDraft {
    let original = &detail.message;
    let date = chrono::DateTime::<chrono::Utc>::from_timestamp(original.date_ts, 0)
        .map(|d| d.format("%d.%m.%Y %H:%M UTC").to_string())
        .unwrap_or_else(|| "дата не указана".into());
    let sender = if original.sender_name.trim().is_empty() {
        original.sender_email.clone()
    } else {
        format_address(&crate::models::Address {
            name: original.sender_name.clone(),
            email: original.sender_email.clone(),
        })
    };
    let mut draft = ComposeDraft {
        account_id: account.id,
        subject: prefix_subject(&original.subject, if kind == "forward" { "Fwd" } else { "Re" }),
        ..Default::default()
    };
    if kind == "forward" {
        draft.text_body = format!(
            "\n\n---------- Пересылаемое письмо ----------\nОт: {sender}\nДата: {date}\nКому: {}\nТема: {}\n\n{}",
            format_addresses(&detail.to),
            original.subject,
            detail.body_text
        );
        draft.attachments = detail
            .attachments
            .iter()
            .filter(|a| !a.is_inline)
            .map(|a| DraftAttachment {
                name: a.name.clone(),
                size: a.size,
                path: None,
                attachment_id: Some(a.id),
            })
            .collect();
        return draft;
    }
    draft.to = original.sender_email.clone();
    draft.in_reply_to = detail.message_id.clone();
    draft.references = if detail.references.trim().is_empty() {
        detail.message_id.clone()
    } else if detail.message_id.is_empty() || detail.references.contains(&detail.message_id) {
        detail.references.trim().to_string()
    } else {
        format!("{} {}", detail.references.trim(), detail.message_id)
    };
    let quoted = detail
        .body_text
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    draft.text_body = format!("\n\n{date}, {sender} пишет:\n{quoted}");
    if kind == "reply_all" {
        let own: HashSet<String> = [account.email.to_ascii_lowercase(), account.username.to_ascii_lowercase()]
            .into_iter()
            .collect();
        let sender_email = original.sender_email.to_ascii_lowercase();
        let mut seen = HashSet::new();
        seen.insert(sender_email.clone());
        let mut cc = Vec::new();
        for address in detail.to.iter().chain(detail.cc.iter()) {
            let email = address.email.to_ascii_lowercase();
            if !own.contains(&email) && seen.insert(email) {
                cc.push(address.clone());
            }
        }
        draft.cc = format_addresses(&cc);
    }
    draft
}

#[tauri::command]
pub fn list_drafts(account_id: i64, state: State<'_, AppState>) -> CmdResult<Vec<ComposeDraft>> {
    state.db.list_drafts(account_id).map_err(err)
}

#[tauri::command]
pub fn save_draft(draft: ComposeDraft, state: State<'_, AppState>) -> CmdResult<ComposeDraft> {
    execute_save_draft(state.inner(), draft)
}

pub fn execute_save_draft(state: &AppState, mut draft: ComposeDraft) -> CmdResult<ComposeDraft> {
    state.db.get_account(draft.account_id).map_err(err)?;
    let now = chrono::Utc::now().timestamp();
    let id = state.db.save_draft(&draft, now).map_err(err)?;
    draft.id = Some(id);
    draft.updated_at = now;
    Ok(draft)
}

#[tauri::command]
pub fn delete_draft(id: i64, state: State<'_, AppState>) -> CmdResult<()> {
    execute_delete_draft(state.inner(), id)
}

pub fn execute_delete_draft(state: &AppState, id: i64) -> CmdResult<()> {
    state.db.delete_draft(id).map_err(err)
}

#[tauri::command]
pub async fn send_mail(
    request: SendRequest,
    state: State<'_, AppState>,
    app: AppHandle,
) -> CmdResult<SendResult> {
    execute_send_mail(request, state.inner(), &app).await
}

pub async fn execute_send_mail(
    request: SendRequest,
    state: &AppState,
    app: &AppHandle,
) -> CmdResult<SendResult> {
    send_mail_inner(request, state, app).await.map_err(err)
}

async fn send_mail_inner(request: SendRequest, state: &AppState, app: &AppHandle) -> AppResult<SendResult> {
    let account = state.db.get_account(request.account_id)?;
    let password = secrets::load_password_async(account.id).await?;
    let attachments = smtp::collect_attachments(&state.db, &request.attachments)?;
    let (message, message_id) = smtp::build_email(&account, &request, &attachments)?;
    let sent_copy = message.formatted();
    tokio::time::timeout(Duration::from_secs(100), smtp::send_email(&account, &password, message))
        .await
        .map_err(|_| AppError::network("Отправка не завершилась за 100 секунд. Проверьте папку «Отправленные» перед повтором."))??;

    let lock = state.account_lock(account.id);
    let _guard = lock.lock().await;
    let mut warning = None;
    let mut saved_to_sent = false;
    let sent_folder = state
        .db
        .list_folders(account.id)?
        .into_iter()
        .find(|f| f.special_use == "sent")
        .map(|f| f.name);
    if let Some(folder) = sent_folder {
        match tokio::time::timeout(Duration::from_secs(60), async {
            let mut client = ImapClient::connect(&account, &password).await?;
            let result = client.append_sent(&folder, &sent_copy).await;
            client.logout().await;
            result
        })
        .await
        {
            Ok(Ok(())) => saved_to_sent = true,
            Ok(Err(error)) => warning = Some(error.to_string()),
            Err(_) => warning = Some("Письмо отправлено, но копия в «Отправленные» не подтверждена: IMAP не ответил вовремя.".into()),
        }
    } else {
        warning = Some("Письмо отправлено, но папка «Отправленные» не найдена: копия не сохранена.".into());
    }
    if let Some(draft_id) = request.draft_id {
        if let Err(error) = state.db.delete_draft(draft_id) {
            warning = Some(format!("Письмо отправлено, но черновик не удалён: {error}"));
        }
    }
    let _ = app.emit("mail-sync", serde_json::json!({ "accountId": account.id }));
    Ok(SendResult { message_id, saved_to_sent, warning })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Address;

    fn account() -> Account {
        Account {
            id: 1,
            name: "Я".into(),
            email: "me@example.org".into(),
            imap_host: "imap.example.org".into(),
            imap_port: 993,
            imap_security: "tls".into(),
            smtp_host: "smtp.example.org".into(),
            smtp_port: 465,
            smtp_security: "tls".into(),
            username: "me@example.org".into(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn detail() -> MessageDetail {
        MessageDetail {
            message: crate::models::MessageSummary {
                id: 5,
                account_id: 1,
                folder: "INBOX".into(),
                uid: 9,
                sender_name: "Анна".into(),
                sender_email: "anna@example.org".into(),
                subject: "Вопрос".into(),
                date_ts: 0,
                ..Default::default()
            },
            to: vec![
                Address { name: "Я".into(), email: "me@example.org".into() },
                Address { name: "Пётр".into(), email: "petr@example.org".into() },
            ],
            cc: vec![Address { name: "Анна".into(), email: "anna@example.org".into() }],
            message_id: "<x@example.org>".into(),
            references: "<older@example.org>".into(),
            body_text: "строка 1\nстрока 2".into(),
            ..Default::default()
        }
    }

    #[test]
    fn reply_all_excludes_self_and_deduplicates() {
        let draft = build_draft_from_message(&detail(), &account(), "reply_all");
        assert_eq!(draft.to, "anna@example.org");
        assert!(draft.cc.contains("petr@example.org"));
        assert!(!draft.cc.to_ascii_lowercase().contains("me@example.org"));
        assert_eq!(draft.cc.matches("anna@example.org").count(), 0);
        assert_eq!(draft.subject, "Re: Вопрос");
        assert!(draft.text_body.contains("> строка 1"));
        assert!(draft.in_reply_to.contains("x@example.org"));
    }

    #[test]
    fn reply_keeps_existing_prefix_and_forward_does_not_thread() {
        let mut d = detail();
        d.message.subject = "Re: Вопрос".into();
        let reply = build_draft_from_message(&d, &account(), "reply");
        assert_eq!(reply.subject, "Re: Вопрос");
        let forward = build_draft_from_message(&d, &account(), "forward");
        assert_eq!(forward.subject, "Fwd: Re: Вопрос");
        assert!(forward.in_reply_to.is_empty());
        assert!(forward.text_body.contains("Пересылаемое письмо"));
    }

    #[test]
    fn name_extraction_decodes_android_content_uri() {
        let path = FilePath::Url(url::Url::parse("content://com.android.providers.downloads.documents/document/primary%3ADownload%2Freport%20final.pdf").unwrap());
        assert_eq!(display_name_of_path(&path), "report final.pdf");
        let path = FilePath::Url(url::Url::parse("content://provider/document/123?display=photo.jpg").unwrap());
        assert_eq!(display_name_of_path(&path), "photo.jpg");
    }

    #[test]
    fn account_input_is_normalized_and_plaintext_is_rejected() {
        let mut input = AccountInput {
            id: None,
            name: "  ".into(),
            email: " me@example.org ".into(),
            imap_host: " imap.example.org ".into(),
            imap_port: 993,
            imap_security: "tls".into(),
            smtp_host: " smtp.example.org ".into(),
            smtp_port: 465,
            smtp_security: "tls".into(),
            username: " me@example.org ".into(),
            password: Some(" p ass ".into()),
        };
        let normalized = normalize_account_input(input.clone()).unwrap();
        assert_eq!(normalized.name, "me@example.org");
        assert_eq!(normalized.password.as_deref(), Some(" p ass "));
        input.imap_security = "none".into();
        assert!(normalize_account_input(input).is_err());
    }
}
