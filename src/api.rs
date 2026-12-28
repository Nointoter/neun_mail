//! Typed access to the Rust Tauri commands. All network and filesystem work
//! happens in the backend; the webview only exchanges JSON-serializable models.
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(inline_js = r#"
export function neun_mail_tauri_available() {
  return Boolean(window.__TAURI__ && window.__TAURI__.core);
}
export function neun_mail_invoke(cmd, args) {
  return window.__TAURI__.core.invoke(cmd, args);
}
export function neun_mail_listen_background(handler) {
  return window.__TAURI__.event.listen("mail-background-sync", (event) => handler(event.payload));
}
export function neun_mail_listen_mcp(handler) {
  return Promise.all([
    window.__TAURI__.event.listen("mcp-approval-request", (event) => handler({ type: "request", request: event.payload })),
    window.__TAURI__.event.listen("mcp-approval-resolved", (event) => handler({ type: "resolved", approvalId: event.payload.id }))
  ]);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = neun_mail_tauri_available)]
    fn tauri_available() -> bool;
    #[wasm_bindgen(js_name = neun_mail_invoke, catch)]
    fn invoke_command(command: &str, args: JsValue) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(js_name = neun_mail_listen_background, catch)]
    fn listen_background_command(
        handler: &Closure<dyn FnMut(JsValue)>,
    ) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(js_name = neun_mail_listen_mcp, catch)]
    fn listen_mcp_command(
        handler: &Closure<dyn FnMut(JsValue)>,
    ) -> Result<js_sys::Promise, JsValue>;
}

fn js_error(value: JsValue) -> String {
    if let Some(text) = value.as_string() {
        return text;
    }
    if let Ok(json) = js_sys::JSON::stringify(&value) {
        let text = String::from(json);
        if !text.is_empty() && text != "null" {
            return text;
        }
    }
    format!("{value:?}")
}

struct Args(js_sys::Object);

impl Args {
    fn new() -> Self {
        Self(js_sys::Object::new())
    }

    fn with<T: Serialize>(self, key: &str, value: T) -> Result<Self, String> {
        let value = serde_wasm_bindgen::to_value(&value)
            .map_err(|error| format!("Не удалось подготовить запрос: {error}"))?;
        js_sys::Reflect::set(&self.0, &JsValue::from_str(key), &value)
            .map_err(|error| format!("Не удалось подготовить запрос: {}", js_error(error)))?;
        Ok(self)
    }
}

async fn invoke<T: DeserializeOwned>(command: &str, args: Args) -> Result<T, String> {
    if !tauri_available() {
        return Err("Интерфейс открыт вне приложения Tauri. Запустите «cargo tauri dev» или установленное приложение.".into());
    }
    let promise = invoke_command(command, args.0.into()).map_err(js_error)?;
    let value = JsFuture::from(promise).await.map_err(js_error)?;
    serde_wasm_bindgen::from_value(value)
        .map_err(|error| format!("Неожиданный ответ приложения: {error}"))
}

macro_rules! command {
    ($name:literal, { $($key:literal : $value:expr),* $(,)? }) => {{
        let args = Args::new()$(.with($key, $value)?)*;
        invoke($name, args)
    }};
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: String,
    pub username: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub id: Option<i64>,
    pub name: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: String,
    pub username: String,
    pub password: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub account_id: i64,
    pub name: String,
    pub display_name: String,
    pub delimiter: String,
    pub special_use: String,
    pub selectable: bool,
    pub uidvalidity: u32,
    pub total_count: u32,
    pub unread_count: u32,
    pub cached_count: u32,
    pub last_synced_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSummary {
    pub id: i64,
    pub account_id: i64,
    pub folder: String,
    pub uid: u32,
    pub sender_name: String,
    pub sender_email: String,
    pub recipients: String,
    pub subject: String,
    pub date_ts: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_answered: bool,
    pub has_attachments: bool,
    pub preview: String,
    pub body_loaded: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMeta {
    pub id: i64,
    pub name: String,
    pub content_type: String,
    pub size: i64,
    pub is_inline: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDetail {
    pub message: MessageSummary,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: String,
    pub body_text: String,
    pub body_html: String,
    pub remote_images_blocked: u32,
    pub allow_remote_images: bool,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<MessageSummary>,
    pub total: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachment {
    pub name: String,
    pub size: i64,
    pub path: Option<String>,
    pub attachment_id: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ComposeDraft {
    pub id: Option<i64>,
    pub account_id: i64,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text_body: String,
    pub in_reply_to: String,
    pub references: String,
    pub attachments: Vec<DraftAttachment>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    pub draft_id: Option<i64>,
    pub account_id: i64,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text_body: String,
    pub in_reply_to: String,
    pub references: String,
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
    pub message_id: String,
    pub saved_to_sent: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionReport {
    pub ok: bool,
    pub imap_ok: bool,
    pub smtp_ok: bool,
    pub imap_message: String,
    pub smtp_message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    pub account_id: i64,
    pub imported: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: u32,
    pub folders: u32,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    pub notifications: bool,
    pub background_sync: bool,
    pub poll_interval_minutes: u32,
    pub tray_enabled: bool,
    pub close_to_tray: bool,
    pub load_remote_images: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            notifications: true,
            background_sync: true,
            poll_interval_minutes: 1,
            tray_enabled: true,
            close_to_tray: true,
            load_remote_images: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub settings: GeneralSettings,
    pub supports_tray: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionOutcome {
    pub ok: bool,
    pub pending: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOptions {
    pub page_size: usize,
    pub offset: u32,
    pub folder: Option<String>,
    pub force_full: bool,
}

impl SyncOptions {
    pub fn for_folder(folder: Option<String>, offset: u32) -> Self {
        Self {
            page_size: 40,
            offset,
            folder,
            force_full: false,
        }
    }
}

pub async fn list_accounts() -> Result<Vec<Account>, String> {
    command!("list_accounts", {}).await
}
pub async fn request_notification_permission() -> Result<bool, String> {
    command!("request_notification_permission", {}).await
}
pub async fn get_general_settings() -> Result<SettingsSnapshot, String> {
    command!("get_general_settings", {}).await
}
pub async fn save_general_settings(settings: &GeneralSettings) -> Result<SettingsSnapshot, String> {
    command!("save_general_settings", { "settings": settings }).await
}
pub async fn listen_background_sync(handler: impl Fn(SyncOutcome) + 'static) -> Result<(), String> {
    if !tauri_available() {
        return Ok(());
    }
    let callback = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
        if let Ok(outcome) = serde_wasm_bindgen::from_value::<SyncOutcome>(value) {
            handler(outcome);
        }
    });
    let promise = listen_background_command(&callback).map_err(js_error)?;
    callback.forget();
    JsFuture::from(promise).await.map_err(js_error)?;
    Ok(())
}
pub async fn confirm_action(message: &str) -> Result<bool, String> {
    command!("confirm_action", { "message": message }).await
}
pub async fn save_account(input: &AccountInput) -> Result<Account, String> {
    command!("save_account", { "input": input }).await
}
pub async fn delete_account(account_id: i64) -> Result<(), String> {
    command!("delete_account", { "accountId": account_id }).await
}
pub async fn test_connection(input: &AccountInput) -> Result<ConnectionReport, String> {
    command!("test_connection", { "input": input }).await
}
pub async fn list_folders(account_id: i64) -> Result<Vec<Folder>, String> {
    command!("list_folders", { "accountId": account_id }).await
}
pub async fn list_messages(
    account_id: i64,
    folder: &str,
    offset: u32,
    limit: u32,
    search: Option<&str>,
) -> Result<MessagePage, String> {
    command!("list_messages", {
        "accountId": account_id, "folder": folder, "offset": offset, "limit": limit, "search": search
    })
    .await
}
pub async fn sync_mail(account_id: i64, options: &SyncOptions) -> Result<SyncOutcome, String> {
    command!("sync_mail", { "accountId": account_id, "options": options }).await
}
pub async fn get_message(id: i64, allow_remote_images: bool) -> Result<MessageDetail, String> {
    command!("get_message", { "id": id, "allowRemoteImages": allow_remote_images }).await
}
pub async fn set_flags(id: i64, read: Option<bool>, starred: Option<bool>) -> Result<ActionOutcome, String> {
    command!("set_flags", { "id": id, "read": read, "starred": starred }).await
}
pub async fn move_message(id: i64, target_folder: &str) -> Result<ActionOutcome, String> {
    command!("move_message", { "id": id, "targetFolder": target_folder }).await
}
pub async fn delete_message(id: i64) -> Result<ActionOutcome, String> {
    command!("delete_message", { "id": id }).await
}
pub async fn pick_attachments() -> Result<Vec<DraftAttachment>, String> {
    command!("pick_attachments", {}).await
}
pub async fn save_attachment(id: i64) -> Result<ActionOutcome, String> {
    command!("save_attachment", { "id": id }).await
}
pub async fn open_attachment(id: i64) -> Result<ActionOutcome, String> {
    command!("open_attachment", { "id": id }).await
}
pub async fn open_url(url: &str) -> Result<(), String> {
    command!("open_url", { "url": url }).await
}
pub async fn compose_start(kind: &str, message_id: Option<i64>, account_id: Option<i64>) -> Result<ComposeDraft, String> {
    command!("compose_start", { "kind": kind, "messageId": message_id, "accountId": account_id }).await
}
pub async fn list_drafts(account_id: i64) -> Result<Vec<ComposeDraft>, String> {
    command!("list_drafts", { "accountId": account_id }).await
}
pub async fn save_draft(draft: &ComposeDraft) -> Result<ComposeDraft, String> {
    command!("save_draft", { "draft": draft }).await
}
pub async fn delete_draft(id: i64) -> Result<(), String> {
    command!("delete_draft", { "id": id }).await
}
pub async fn send_mail(request: &SendRequest) -> Result<SendResult, String> {
    command!("send_mail", { "request": request }).await
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalField {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub fields: Vec<ApprovalField>,
    pub warning: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalStatus {
    pub approval_id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub message: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum McpApprovalEvent {
    Request { request: ApprovalView },
    Resolved {
        #[serde(rename = "approvalId")]
        approval_id: String,
    },
}

pub async fn mcp_pending_approvals() -> Result<Vec<ApprovalView>, String> {
    command!("mcp_pending_approvals", {}).await
}

pub async fn mcp_decide_approval(id: &str, approve: bool) -> Result<ApprovalStatus, String> {
    command!("mcp_decide_approval", { "id": id, "approve": approve }).await
}

pub async fn listen_mcp_approvals(
    handler: impl Fn(McpApprovalEvent) + 'static,
) -> Result<(), String> {
    if !tauri_available() {
        return Ok(());
    }
    let callback = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
        if let Ok(event) = serde_wasm_bindgen::from_value::<McpApprovalEvent>(value) {
            handler(event);
        }
    });
    let promise = listen_mcp_command(&callback).map_err(js_error)?;
    callback.forget();
    JsFuture::from(promise).await.map_err(js_error)?;
    Ok(())
}
