use crate::api::{
    self, Account, AccountInput, Address, ComposeDraft, ConnectionReport, Folder, MessageDetail,
    GeneralSettings, MessageSummary, SendRequest, SyncOptions,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

const PAGE: u32 = 40;
const MAX_VIEW: usize = 1000;
const THEME_KEY: &str = "neun-mail-theme";

// ───────────────────────────── small helpers ─────────────────────────────

fn target_value(event: &web_sys::Event) -> String {
    event
        .target()
        .and_then(|target| js_sys::Reflect::get(&target, &JsValue::from_str("value")).ok())
        .and_then(|value| value.as_string())
        .unwrap_or_default()
}

fn target_checked(event: &web_sys::Event) -> bool {
    event
        .target()
        .and_then(|target| js_sys::Reflect::get(&target, &JsValue::from_str("checked")).ok())
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

async fn confirm(message: &str) -> bool {
    api::confirm_action(message).await.unwrap_or(false)
}

/// Approval dialogs must own keyboard focus: a focused control behind the
/// overlay must not be activated with Enter while the user reads the request.
fn focus_mcp_reject_button() {
    let Some(window) = web_sys::window() else { return };
    let window_for_focus = window.clone();
    let callback = Closure::once_into_js(move || {
        if let Some(element) = window_for_focus
            .document()
            .and_then(|document| document.get_element_by_id("mcp-approval-reject"))
            .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = element.focus();
        }
    });
    let _ = window.request_animation_frame(callback.unchecked_ref::<js_sys::Function>());
}

fn load_theme() -> String {
    if let Some(window) = web_sys::window() {
        if let Ok(Some(storage)) = window.local_storage() {
            if let Ok(Some(saved)) = storage.get_item(THEME_KEY) {
                if saved == "dark" || saved == "light" {
                    return saved;
                }
            }
        }
        if let Ok(Some(media)) = window.match_media("(prefers-color-scheme: dark)") {
            if media.matches() {
                return "dark".into();
            }
        }
    }
    "light".into()
}

fn apply_theme(theme: &str) {
    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
    {
        let _ = element.set_attribute("data-theme", theme);
    }
    // On Android MainActivity exposes this tiny bridge so the status-bar
    // icons follow the in-app theme, not just the system dark-mode setting.
    // It is a no-op on desktop and if the bridge is unavailable.
    let dark = theme == "dark";
    if let Some(window) = web_sys::window() {
        let window: JsValue = window.into();
        if let Ok(bridge) = js_sys::Reflect::get(&window, &JsValue::from_str("__neunSystemBars")) {
            if let Ok(setter) = js_sys::Reflect::get(&bridge, &JsValue::from_str("setDarkTheme")) {
                if let Ok(setter) = setter.dyn_into::<js_sys::Function>() {
                    let _ = setter.call1(&bridge, &JsValue::from_bool(dark));
                }
            }
        }
    }
}

/// Android WebView can report `env(safe-area-inset-top)` as 0 in landscape
/// while the status bar still overlays the page. Ask MainActivity for the
/// real status-bar inset on load and on every viewport change; the bridge
/// writes `--neun-status-inset`, which CSS combines with `env()`.
fn sync_native_status_bar_inset() {
    let Some(window) = web_sys::window() else { return };
    let Ok(bridge) = js_sys::Reflect::get(&window, &JsValue::from_str("__neunSystemBars")) else {
        return;
    };
    if bridge.is_undefined() || bridge.is_null() {
        return;
    }
    if let Ok(request) = js_sys::Reflect::get(&bridge, &JsValue::from_str("requestStatusBarInset")) {
        if let Ok(request) = request.dyn_into::<js_sys::Function>() {
            let _ = request.call0(&bridge);
        }
    }
}

fn save_theme(theme: &str) {
    if let Some(storage) = web_sys::window().and_then(|window| window.local_storage().ok().flatten()) {
        let _ = storage.set_item(THEME_KEY, theme);
    }
    apply_theme(theme);
}

fn date_from_ts(ts: i64) -> js_sys::Date {
    js_sys::Date::new(&JsValue::from_f64(ts as f64 * 1000.0))
}

fn format_list_date(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let date = date_from_ts(ts);
    let now = js_sys::Date::new_0();
    if date.get_full_year() == now.get_full_year()
        && date.get_month() == now.get_month()
        && date.get_date() == now.get_date()
    {
        format!("{:02}:{:02}", date.get_hours(), date.get_minutes())
    } else if date.get_full_year() == now.get_full_year() {
        format!("{:02}.{:02}", date.get_date(), date.get_month() + 1)
    } else {
        format!(
            "{:02}.{:02}.{:02}",
            date.get_date(),
            date.get_month() + 1,
            date.get_full_year() % 100
        )
    }
}

fn format_full_date(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let date = date_from_ts(ts);
    format!(
        "{:02}.{:02}.{:04}, {:02}:{:02}",
        date.get_date(),
        date.get_month() + 1,
        date.get_full_year(),
        date.get_hours(),
        date.get_minutes()
    )
}

fn format_size(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    if bytes < 1024.0 {
        format!("{:.0} Б", bytes)
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} КБ", bytes / 1024.0)
    } else {
        format!("{:.1} МБ", bytes / (1024.0 * 1024.0))
    }
}

fn sender_label(name: &str, email: &str) -> String {
    if name.trim().is_empty() {
        email.to_string()
    } else {
        name.trim().to_string()
    }
}

fn initials(name: &str, email: &str) -> String {
    let source = if name.trim().is_empty() { email.trim() } else { name.trim() };
    source
        .chars()
        .find(|character| character.is_alphanumeric())
        .map(|character| character.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into())
}

fn subject_label(subject: &str) -> String {
    if subject.trim().is_empty() {
        "(без темы)".into()
    } else {
        subject.to_string()
    }
}

fn format_addresses(addresses: &[Address]) -> String {
    addresses
        .iter()
        .map(|address| {
            if address.name.trim().is_empty() {
                address.email.clone()
            } else {
                format!("{} <{}>", address.name.trim(), address.email)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn folder_icon(special_use: &str) -> &'static str {
    match special_use {
        "inbox" => "📥",
        "sent" => "📤",
        "drafts" => "📝",
        "trash" => "🗑",
        "junk" => "⚠",
        "archive" => "🗄",
        _ => "📁",
    }
}

fn choose_initial_folder(folders: &[Folder]) -> Option<Folder> {
    folders
        .iter()
        .filter(|folder| folder.selectable)
        .find(|folder| folder.special_use == "inbox")
        .or_else(|| {
            folders
                .iter()
                .filter(|folder| folder.selectable)
                .find(|folder| folder.name.eq_ignore_ascii_case("INBOX"))
        })
        .or_else(|| folders.iter().find(|folder| folder.selectable))
        .cloned()
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut short = text.chars().take(limit).collect::<String>();
    short.push('…');
    short
}

fn short_url(url: &str) -> String {
    let clean = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    shorten(clean, 64)
}

/// Extract links from the already-sanitized HTML body. They are rendered as
/// separate buttons that go through the backend's `open_url` allowlist.
fn extract_links(html: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = html;
    while let Some(position) = rest.find("href=\"") {
        let after = &rest[position + 6..];
        let Some(end) = after.find('"') else { break };
        let raw = &after[..end];
        let url = raw
            .replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("&#x27;", "'");
        let lower = url.to_ascii_lowercase();
        if (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:"))
            && url.len() <= 2048
            && !links.contains(&url)
        {
            links.push(url);
        }
        rest = &after[end + 1..];
    }
    links
}

fn wrap_email_html(body: &str) -> String {
    // HTML emails bring their own backgrounds, usually white. Never let the
    // app's dark theme recolor the text inside the iframe: a light canvas and
    // dark default text keep messages readable in either app theme.
    let style = concat!(
        "html,body{margin:0;padding:0;background:#ffffff;color:#1c2430;color-scheme:light;",
        "font:15px/1.62 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;overflow-wrap:anywhere;}",
        "body{padding:4px 2px 20px;}img{max-width:100%;height:auto;}",
        "a{color:#1d6fe0;}blockquote{margin:0.6em 0;padding-left:0.9em;border-left:3px solid #d6deea;color:#526075;}",
        "pre{white-space:pre-wrap;font:inherit;}table{max-width:100%;border-collapse:collapse;}",
        "td,th{vertical-align:top;}*{max-width:100%;}"
    );
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light\"><meta name=\"referrer\" content=\"no-referrer\"><base target=\"_blank\"><style>{style}</style></head><body>{body}</body></html>"
    )
}

// ───────────────────────────── account form ─────────────────────────────

#[derive(Clone, Debug)]
struct AccountForm {
    id: Option<i64>,
    name: String,
    email: String,
    imap_host: String,
    imap_port: String,
    imap_security: String,
    smtp_host: String,
    smtp_port: String,
    smtp_security: String,
    username: String,
    password: String,
}

impl AccountForm {
    fn blank() -> Self {
        Self {
            id: None,
            name: String::new(),
            email: String::new(),
            imap_host: String::new(),
            imap_port: "993".into(),
            imap_security: "tls".into(),
            smtp_host: String::new(),
            smtp_port: "465".into(),
            smtp_security: "tls".into(),
            username: String::new(),
            password: String::new(),
        }
    }

    fn from_account(account: &Account) -> Self {
        Self {
            id: Some(account.id),
            name: account.name.clone(),
            email: account.email.clone(),
            imap_host: account.imap_host.clone(),
            imap_port: account.imap_port.to_string(),
            imap_security: account.imap_security.clone(),
            smtp_host: account.smtp_host.clone(),
            smtp_port: account.smtp_port.to_string(),
            smtp_security: account.smtp_security.clone(),
            username: account.username.clone(),
            password: String::new(),
        }
    }

    fn to_input(&self) -> Result<AccountInput, String> {
        let imap_port: u16 = self
            .imap_port
            .trim()
            .parse()
            .map_err(|_| "Порт IMAP должен быть числом от 1 до 65535.".to_string())?;
        let smtp_port: u16 = self
            .smtp_port
            .trim()
            .parse()
            .map_err(|_| "Порт SMTP должен быть числом от 1 до 65535.".to_string())?;
        if imap_port == 0 || smtp_port == 0 {
            return Err("Порт должен быть от 1 до 65535.".into());
        }
        Ok(AccountInput {
            id: self.id,
            name: self.name.trim().to_string(),
            email: self.email.trim().to_string(),
            imap_host: self.imap_host.trim().to_string(),
            imap_port,
            imap_security: self.imap_security.clone(),
            smtp_host: self.smtp_host.trim().to_string(),
            smtp_port,
            smtp_security: self.smtp_security.clone(),
            username: self.username.trim().to_string(),
            password: if self.password.is_empty() {
                None
            } else {
                Some(self.password.clone())
            },
        })
    }
}

fn update_account_form(ui: Ui, apply: impl FnOnce(&mut AccountForm)) {
    ui.account_form.update(|form| {
        if let Some(form) = form {
            apply(form);
        }
    });
}

fn update_general_settings(ui: Ui, apply: impl FnOnce(&mut GeneralSettings)) {
    ui.settings_draft.update(|draft| {
        if let Some(draft) = draft {
            apply(draft);
        }
    });
}

// ───────────────────────────── application state ─────────────────────────────

#[derive(Clone, Copy)]
struct Ui {
    accounts: RwSignal<Vec<Account>>,
    selected_account: RwSignal<Option<i64>>,
    folders: RwSignal<Vec<Folder>>,
    selected_folder: RwSignal<Option<String>>,
    messages: RwSignal<Vec<MessageSummary>>,
    total_messages: RwSignal<u32>,
    search_input: RwSignal<String>,
    search_query: RwSignal<String>,
    selected_message: RwSignal<Option<MessageDetail>>,
    show_html: RwSignal<bool>,
    theme: RwSignal<String>,
    view: RwSignal<&'static str>,
    list_loading: RwSignal<bool>,
    detail_loading: RwSignal<bool>,
    reader_request: RwSignal<u64>,
    syncing: RwSignal<bool>,
    loading_more: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    toast: RwSignal<Option<String>>,
    compose: RwSignal<Option<ComposeDraft>>,
    compose_busy: RwSignal<bool>,
    compose_sending: RwSignal<bool>,
    compose_error: RwSignal<Option<String>>,
    compose_info: RwSignal<Option<String>>,
    account_form: RwSignal<Option<AccountForm>>,
    account_report: RwSignal<Option<ConnectionReport>>,
    account_testing: RwSignal<bool>,
    account_saving: RwSignal<bool>,
    account_error: RwSignal<Option<String>>,
    drafts: RwSignal<Option<Vec<ComposeDraft>>>,
    notification_prompted: RwSignal<bool>,
    settings: RwSignal<Option<api::SettingsSnapshot>>,
    settings_draft: RwSignal<Option<GeneralSettings>>,
    settings_saving: RwSignal<bool>,
    mcp_approvals: RwSignal<Vec<api::ApprovalView>>,
    mcp_deciding: RwSignal<Option<String>>,
}

impl Ui {
    fn new() -> Self {
        let theme = load_theme();
        apply_theme(&theme);
        Self {
            accounts: RwSignal::new(Vec::new()),
            selected_account: RwSignal::new(None),
            folders: RwSignal::new(Vec::new()),
            selected_folder: RwSignal::new(None),
            messages: RwSignal::new(Vec::new()),
            total_messages: RwSignal::new(0),
            search_input: RwSignal::new(String::new()),
            search_query: RwSignal::new(String::new()),
            selected_message: RwSignal::new(None),
            show_html: RwSignal::new(true),
            theme: RwSignal::new(theme),
            view: RwSignal::new("folders"),
            list_loading: RwSignal::new(false),
            detail_loading: RwSignal::new(false),
            reader_request: RwSignal::new(0),
            syncing: RwSignal::new(false),
            loading_more: RwSignal::new(false),
            error: RwSignal::new(None),
            toast: RwSignal::new(None),
            compose: RwSignal::new(None),
            compose_busy: RwSignal::new(false),
            compose_sending: RwSignal::new(false),
            compose_error: RwSignal::new(None),
            compose_info: RwSignal::new(None),
            account_form: RwSignal::new(None),
            account_report: RwSignal::new(None),
            account_testing: RwSignal::new(false),
            account_saving: RwSignal::new(false),
            account_error: RwSignal::new(None),
            drafts: RwSignal::new(None),
            notification_prompted: RwSignal::new(false),
            settings: RwSignal::new(None),
            settings_draft: RwSignal::new(None),
            settings_saving: RwSignal::new(false),
            mcp_approvals: RwSignal::new(Vec::new()),
            mcp_deciding: RwSignal::new(None),
        }
    }

    /// Close the topmost dismissible layer. Returns `true` when the action was
    /// consumed. A pending MCP decision is deliberately not dismissible: it
    /// blocks Back just like Escape and backdrop clicks.
    fn close_top_layer(self) -> bool {
        if self.mcp_approvals.with(|items| !items.is_empty()) {
            return true;
        }
        if self.drafts.get().is_some() {
            self.drafts.set(None);
            return true;
        }
        if self.compose.get().is_some() {
            spawn_local(async move { self.close_compose().await });
            return true;
        }
        if self.settings_draft.get().is_some() {
            self.settings_draft.set(None);
            return true;
        }
        if self.account_form.get().is_some() {
            self.close_account_form();
            return true;
        }
        false
    }

    /// Leave the reading pane, cancelling any in-flight message request so a
    /// late response cannot restore the letter after the user went back.
    fn leave_reader(self) {
        self.reader_request.update(|request| *request = request.wrapping_add(1));
        self.detail_loading.set(false);
        self.selected_message.set(None);
        self.view.set("list");
    }

    /// Android system/gesture Back: overlays first, then reader -> list ->
    /// folders. At the root we return `false` so the native side can move the
    /// task to the background instead of destroying the app.
    fn handle_back(self) -> bool {
        if self.close_top_layer() {
            return true;
        }
        if self.view.get() == "reader" || self.selected_message.get().is_some() {
            self.leave_reader();
            return true;
        }
        if self.view.get() == "list" {
            self.view.set("folders");
            return true;
        }
        false
    }

    fn request_notifications_once(self) {
        if self.notification_prompted.get() {
            return;
        }
        self.notification_prompted.set(true);
        spawn_local(async move {
            match api::request_notification_permission().await {
                Ok(true) => {}
                Ok(false) => self.toast.set(Some(
                    "Уведомления о новых письмах отключены в настройках системы.".into(),
                )),
                Err(error) => self
                    .toast
                    .set(Some(format!("Не удалось включить уведомления: {error}"))),
            }
        });
    }

    fn maybe_request_notifications_once(self) {
        let enabled = self
            .settings
            .with(|snapshot| snapshot.as_ref().is_some_and(|snapshot| snapshot.settings.notifications));
        if enabled && self.accounts.with(|accounts| !accounts.is_empty()) {
            self.request_notifications_once();
        }
    }

    fn open_general_settings(self) {
        if let Some(snapshot) = self.settings.get() {
            self.settings_draft.set(Some(snapshot.settings));
        }
    }

    async fn save_general_settings(self) {
        if self.settings_saving.get() {
            return;
        }
        let Some(mut draft) = self.settings_draft.get() else {
            return;
        };
        self.settings_saving.set(true);
        let mut notice = None;
        if draft.notifications {
            match api::request_notification_permission().await {
                Ok(true) => {}
                Ok(false) => {
                    draft.notifications = false;
                    notice = Some(
                        "Система не разрешила уведомления — они остались выключены.".to_string(),
                    );
                }
                Err(error) => {
                    self.settings_saving.set(false);
                    self.toast
                        .set(Some(format!("Не удалось запросить разрешение: {error}")));
                    return;
                }
            }
        }
        match api::save_general_settings(&draft).await {
            Ok(snapshot) => {
                let remote_images_changed =
                    self.remote_images_enabled() != snapshot.settings.load_remote_images;
                self.settings.set(Some(snapshot));
                self.settings_draft.set(None);
                if remote_images_changed {
                    if let Some(id) = self.selected_message.get().map(|detail| detail.message.id) {
                        self.open_message_default(id);
                    }
                }
                self.toast
                    .set(Some(notice.unwrap_or_else(|| "Настройки сохранены.".to_string())));
            }
            Err(error) => {
                self.toast
                    .set(Some(format!("Не удалось сохранить настройки: {error}")));
            }
        }
        self.settings_saving.set(false);
    }

    fn bootstrap(self) {
        spawn_local(async move {
            match api::get_general_settings().await {
                Ok(snapshot) => self.settings.set(Some(snapshot)),
                Err(error) => self.error.set(Some(error)),
            }
            match api::list_accounts().await {
                Ok(accounts) => {
                    self.accounts.set(accounts.clone());
                    if let Some(first) = accounts.first() {
                        self.maybe_request_notifications_once();
                        self.select_account(first.id);
                    }
                }
                Err(error) => self.error.set(Some(error)),
            }
        });
    }

    async fn reload_accounts(self, preferred: Option<i64>) {
        match api::list_accounts().await {
            Ok(accounts) => {
                self.accounts.set(accounts.clone());
                self.maybe_request_notifications_once();
                let next = preferred
                    .filter(|id| accounts.iter().any(|account| account.id == *id))
                    .or_else(|| {
                        self.selected_account
                            .get()
                            .filter(|id| accounts.iter().any(|account| account.id == *id))
                    })
                    .or_else(|| accounts.first().map(|account| account.id));
                if let Some(id) = next {
                    if preferred.is_some() || self.selected_account.get() != Some(id) || self.folders.get().is_empty() {
                        self.select_account(id);
                    }
                } else {
                    self.selected_account.set(None);
                    self.selected_folder.set(None);
                    self.folders.set(Vec::new());
                    self.messages.set(Vec::new());
                    self.selected_message.set(None);
                    self.total_messages.set(0);
                    self.view.set("folders");
                }
            }
            Err(error) => self.error.set(Some(error)),
        }
    }

    fn select_account(self, id: i64) {
        spawn_local(async move { self.select_account_async(id).await });
    }

    async fn select_account_async(self, id: i64) {
        self.selected_account.set(Some(id));
        self.selected_folder.set(None);
        self.selected_message.set(None);
        self.folders.set(Vec::new());
        self.messages.set(Vec::new());
        self.total_messages.set(0);
        self.search_input.set(String::new());
        self.search_query.set(String::new());
        self.view.set("folders");
        self.error.set(None);
        self.drafts.set(None);

        let mut folders = match api::list_folders(id).await {
            Ok(folders) => folders,
            Err(error) => {
                self.error.set(Some(error));
                return;
            }
        };
        if folders.is_empty() {
            self.syncing.set(true);
            let outcome = api::sync_mail(id, &SyncOptions::for_folder(None, 0)).await;
            self.syncing.set(false);
            match outcome {
                Ok(outcome) => {
                    self.toast.set(Some(outcome.message));
                    match api::list_folders(id).await {
                        Ok(loaded) => folders = loaded,
                        Err(error) => {
                            self.error.set(Some(error));
                            return;
                        }
                    }
                }
                Err(error) => {
                    self.error.set(Some(error));
                    return;
                }
            }
        }
        self.folders.set(folders.clone());
        if let Some(folder) = choose_initial_folder(&folders) {
            self.select_folder(folder.name);
        } else if self.error.get().is_none() {
            self.error.set(Some("В аккаунте не найдено доступных папок.".into()));
        }
    }

    fn select_folder(self, name: String) {
        spawn_local(async move { self.select_folder_async(name).await });
    }

    async fn select_folder_async(self, name: String) {
        self.selected_folder.set(Some(name));
        self.selected_message.set(None);
        self.search_input.set(String::new());
        self.search_query.set(String::new());
        self.view.set("list");
        self.load_messages_n(PAGE).await;
    }

    async fn load_messages_n(self, limit: u32) {
        let Some(account_id) = self.selected_account.get() else { return };
        let Some(folder) = self.selected_folder.get() else { return };
        self.list_loading.set(true);
        let query = self.search_query.get();
        let query = query.trim();
        let search = if query.is_empty() { None } else { Some(query) };
        match api::list_messages(account_id, &folder, 0, limit.min(MAX_VIEW as u32), search).await {
            Ok(page) => {
                self.messages.set(page.messages);
                self.total_messages.set(page.total);
            }
            Err(error) => self.error.set(Some(error)),
        }
        self.list_loading.set(false);
    }

    async fn refresh(self) {
        if self.syncing.get() {
            return;
        }
        let Some(account_id) = self.selected_account.get() else {
            return;
        };
        let folder = self.selected_folder.get();
        self.syncing.set(true);
        self.error.set(None);
        let options = SyncOptions::for_folder(folder.clone(), 0);
        match api::sync_mail(account_id, &options).await {
            Ok(outcome) => self.toast.set(Some(outcome.message)),
            Err(error) => self.error.set(Some(error)),
        }
        if let Ok(loaded) = api::list_folders(account_id).await {
            self.folders.set(loaded.clone());
            let still_exists = folder
                .as_ref()
                .is_some_and(|name| loaded.iter().any(|item| item.name == *name));
            if !still_exists {
                if let Some(next) = choose_initial_folder(&loaded) {
                    self.selected_folder.set(Some(next.name));
                }
            }
        }
        if self.selected_folder.get().is_some() {
            self.load_messages_n(PAGE).await;
        }
        self.syncing.set(false);
    }

    async fn load_more(self) {
        if self.loading_more.get() || !self.search_query.get().trim().is_empty() {
            return;
        }
        let Some(account_id) = self.selected_account.get() else { return };
        let Some(folder) = self.selected_folder.get() else { return };
        let cached = self.messages.with(|messages| messages.len());
        if cached >= MAX_VIEW {
            self.toast.set(Some("Показано максимальное число писем. Уточните поиск или перейдите в другую папку.".into()));
            return;
        }
        self.loading_more.set(true);
        let result = api::sync_mail(
            account_id,
            &SyncOptions::for_folder(Some(folder.clone()), cached as u32),
        )
        .await;
        self.loading_more.set(false);
        match result {
            Ok(_) => {
                if let Ok(loaded) = api::list_folders(account_id).await {
                    self.folders.set(loaded);
                }
                self.load_messages_n((cached as u32 + PAGE).min(MAX_VIEW as u32)).await;
            }
            Err(error) => self.error.set(Some(error)),
        }
    }

    async fn search_now(self) {
        let query = self.search_input.get().trim().to_string();
        self.search_query.set(query.clone());
        let limit = if query.is_empty() { PAGE } else { 200 };
        self.load_messages_n(limit).await;
    }

    async fn clear_search(self) {
        self.search_input.set(String::new());
        self.search_query.set(String::new());
        self.load_messages_n(PAGE).await;
    }

    fn can_load_more(&self) -> bool {
        if !self.search_query.get().trim().is_empty() {
            return false;
        }
        let Some(folder) = self.selected_folder.get() else { return false };
        let remote_total = self.folders.with(|folders| {
            folders
                .iter()
                .find(|item| item.name == folder)
                .map(|item| item.total_count as usize)
                .unwrap_or(0)
        });
        let local_len = self.messages.with(|messages| messages.len());
        let local_total = self.total_messages.get() as usize;
        local_len < MAX_VIEW && local_len < remote_total.max(local_total)
    }

    fn open_message(self, id: i64, allow_remote_images: bool) {
        spawn_local(async move { self.open_message_async(id, allow_remote_images).await });
    }

    fn remote_images_enabled(self) -> bool {
        self.settings.with(|snapshot| {
            snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.settings.load_remote_images)
        })
    }

    fn open_message_default(self, id: i64) {
        self.open_message(id, self.remote_images_enabled());
    }

    async fn open_message_async(self, id: i64, allow_remote_images: bool) {
        if self.detail_loading.get() {
            return;
        }
        self.detail_loading.set(true);
        self.view.set("reader");
        if !allow_remote_images {
            self.selected_message.set(None);
        }
        let request = self.reader_request.get().wrapping_add(1);
        self.reader_request.set(request);
        let result = api::get_message(id, allow_remote_images).await;
        if self.reader_request.get() != request {
            return;
        }
        match result {
            Ok(detail) => {
                let has_html = !detail.body_html.trim().is_empty();
                let was_unread = !detail.message.is_read;
                self.show_html.set(has_html);
                self.selected_message.set(Some(detail));
                // Opening an unread letter asks the server to mark it read.
                // Failure must not prevent reading the already loaded body.
                if was_unread && api::set_flags(id, Some(true), None).await.is_ok() {
                    self.set_read_local(id, true);
                    if let Some(account_id) = self.selected_account.get() {
                        if let Ok(folders) = api::list_folders(account_id).await {
                            self.folders.set(folders);
                        }
                    }
                }
            }
            Err(error) => self.error.set(Some(error)),
        }
        self.detail_loading.set(false);
    }

    fn set_read_local(self, id: i64, read: bool) {
        self.messages.update(|messages| {
            if let Some(message) = messages.iter_mut().find(|message| message.id == id) {
                message.is_read = read;
            }
        });
        self.selected_message.update(|detail| {
            if let Some(detail) = detail {
                if detail.message.id == id {
                    detail.message.is_read = read;
                }
            }
        });
    }

    async fn toggle_read_current(self) {
        let Some(detail) = self.selected_message.get() else { return };
        let id = detail.message.id;
        let read = !detail.message.is_read;
        match api::set_flags(id, Some(read), None).await {
            Ok(_) => {
                self.set_read_local(id, read);
                if let Some(account_id) = self.selected_account.get() {
                    if let Ok(folders) = api::list_folders(account_id).await {
                        self.folders.set(folders);
                    }
                }
            }
            Err(error) => self.error.set(Some(format!("Не удалось изменить статус прочтения: {error}"))),
        }
    }

    async fn toggle_star(self, id: i64) {
        let current = self
            .selected_message
            .with(|detail| {
                detail
                    .as_ref()
                    .filter(|detail| detail.message.id == id)
                    .map(|detail| detail.message.is_starred)
            })
            .or_else(|| {
                self.messages.with(|messages| {
                    messages.iter().find(|message| message.id == id).map(|message| message.is_starred)
                })
            })
            .unwrap_or(false);
        let starred = !current;
        match api::set_flags(id, None, Some(starred)).await {
            Ok(_) => {
                self.messages.update(|messages| {
                    if let Some(message) = messages.iter_mut().find(|message| message.id == id) {
                        message.is_starred = starred;
                    }
                });
                self.selected_message.update(|detail| {
                    if let Some(detail) = detail {
                        if detail.message.id == id {
                            detail.message.is_starred = starred;
                        }
                    }
                });
            }
            Err(error) => self.error.set(Some(format!("Не удалось изменить пометку: {error}"))),
        }
    }

    async fn reload_folder_lists(self, account_id: i64) {
        if let Ok(folders) = api::list_folders(account_id).await {
            self.folders.set(folders);
        }
        self.load_messages_n(PAGE).await;
    }

    async fn apply_background_sync(self, outcome: api::SyncOutcome) {
        if self.selected_account.get() != Some(outcome.account_id) {
            return;
        }
        if let Ok(folders) = api::list_folders(outcome.account_id).await {
            self.folders.set(folders);
        }
        if self.selected_folder.get().is_some() {
            let limit = self
                .messages
                .with(|messages| messages.len().max(PAGE as usize).min(MAX_VIEW)) as u32;
            self.load_messages_n(limit).await;
        }
    }

    async fn delete_current(self) {
        let Some(detail) = self.selected_message.get() else { return };
        let id = detail.message.id;
        let folder = detail.message.folder.clone();
        let is_trash = self.folders.with(|folders| {
            folders
                .iter()
                .any(|item| item.name == folder && item.special_use == "trash")
        });
        if is_trash
            && !confirm("Это письмо уже в корзине. Удалить его безвозвратно?").await
        {
            return;
        }
        match api::delete_message(id).await {
            Ok(outcome) => {
                self.toast.set(Some(outcome.message));
                self.selected_message.set(None);
                self.view.set("list");
                if let Some(account_id) = self.selected_account.get() {
                    self.reload_folder_lists(account_id).await;
                }
            }
            Err(error) => self.error.set(Some(format!("Не удалось удалить письмо: {error}"))),
        }
    }

    async fn move_current(self, target_folder: String) {
        let Some(detail) = self.selected_message.get() else { return };
        if target_folder.is_empty() {
            return;
        }
        let id = detail.message.id;
        match api::move_message(id, &target_folder).await {
            Ok(outcome) => {
                self.toast.set(Some(outcome.message));
                self.selected_message.set(None);
                self.view.set("list");
                if let Some(account_id) = self.selected_account.get() {
                    self.reload_folder_lists(account_id).await;
                }
            }
            Err(error) => self.error.set(Some(format!("Не удалось переместить письмо: {error}"))),
        }
    }

    fn open_compose(self, kind: &'static str, message_id: Option<i64>) {
        spawn_local(async move {
            let Some(account_id) = self.selected_account.get() else {
                self.error.set(Some("Сначала добавьте и выберите аккаунт.".into()));
                return;
            };
            match api::compose_start(kind, message_id, Some(account_id)).await {
                Ok(draft) => {
                    self.compose_error.set(None);
                    self.compose_info.set(None);
                    self.compose_sending.set(false);
                    self.compose_busy.set(false);
                    self.compose.set(Some(draft));
                }
                Err(error) => self.error.set(Some(error)),
            }
        });
    }

    async fn close_compose(self) {
        if self.compose_sending.get() {
            return;
        }
        let has_draft = self.compose.with(|draft| draft.is_some());
        if !has_draft {
            return;
        }
        if !confirm("Закрыть редактор письма? Несохранённые изменения будут потеряны.").await {
            return;
        }
        self.compose.set(None);
        self.compose_error.set(None);
        self.compose_info.set(None);
    }

    async fn save_compose_draft(self, close_after: bool) {
        if self.compose_busy.get() || self.compose_sending.get() {
            return;
        }
        let Some(draft) = self.compose.get() else { return };
        self.compose_busy.set(true);
        self.compose_error.set(None);
        match api::save_draft(&draft).await {
            Ok(saved) => {
                self.compose.set(Some(saved));
                if close_after {
                    self.compose.set(None);
                    self.compose_info.set(None);
                    self.toast.set(Some("Черновик сохранён.".into()));
                } else {
                    self.compose_info.set(Some("Черновик сохранён.".into()));
                }
            }
            Err(error) => self.compose_error.set(Some(error)),
        }
        self.compose_busy.set(false);
    }

    async fn send_compose(self) {
        if self.compose_busy.get() || self.compose_sending.get() {
            return;
        }
        let Some(draft) = self.compose.get() else { return };
        let mut problems = Vec::new();
        if draft.to.trim().is_empty() && draft.cc.trim().is_empty() && draft.bcc.trim().is_empty() {
            problems.push("Укажите хотя бы одного получателя.");
        }
        if draft.subject.trim().is_empty() {
            problems.push("Укажите тему письма.");
        }
        if !problems.is_empty() {
            self.compose_error.set(Some(problems.join(" ")));
            return;
        }
        let account_id = draft.account_id;
        let request = SendRequest {
            draft_id: draft.id,
            account_id,
            to: draft.to.clone(),
            cc: draft.cc.clone(),
            bcc: draft.bcc.clone(),
            subject: draft.subject.clone(),
            text_body: draft.text_body.clone(),
            in_reply_to: draft.in_reply_to.clone(),
            references: draft.references.clone(),
            attachments: draft.attachments.clone(),
        };
        self.compose_sending.set(true);
        self.compose_error.set(None);
        self.compose_info.set(Some("Отправляем письмо…".into()));
        match api::send_mail(&request).await {
            Ok(result) => {
                self.compose_sending.set(false);
                self.compose.set(None);
                self.compose_info.set(None);
                let mut message = "Письмо отправлено.".to_string();
                if let Some(warning) = result.warning {
                    message.push(' ');
                    message.push_str(&warning);
                }
                self.toast.set(Some(message));
                // Best-effort refresh of the Sent folder in the background.
                let ui = self;
                spawn_local(async move {
                    if ui.selected_account.get() != Some(account_id) {
                        return;
                    }
                    if let Ok(folders) = api::list_folders(account_id).await {
                        ui.folders.set(folders.clone());
                        if let Some(sent) = folders
                            .iter()
                            .find(|folder| folder.special_use == "sent")
                            .cloned()
                        {
                            let _ = api::sync_mail(
                                account_id,
                                &SyncOptions::for_folder(Some(sent.name.clone()), 0),
                            )
                            .await;
                            if let Ok(updated) = api::list_folders(account_id).await {
                                ui.folders.set(updated);
                            }
                            if ui.selected_folder.get().as_deref() == Some(sent.name.as_str()) {
                                ui.load_messages_n(PAGE).await;
                            }
                        }
                    }
                });
            }
            Err(error) => {
                self.compose_sending.set(false);
                self.compose_info.set(None);
                self.compose_error.set(Some(error));
            }
        }
    }

    async fn pick_attachments(self) {
        if self.compose_busy.get() || self.compose_sending.get() {
            return;
        }
        self.compose_busy.set(true);
        self.compose_error.set(None);
        match api::pick_attachments().await {
            Ok(picked) => {
                if !picked.is_empty() {
                    self.compose.update(|draft| {
                        if let Some(draft) = draft {
                            for attachment in picked {
                                if draft.attachments.len() < 50 {
                                    draft.attachments.push(attachment);
                                }
                            }
                        }
                    });
                }
            }
            Err(error) => self.compose_error.set(Some(error)),
        }
        self.compose_busy.set(false);
    }

    fn remove_attachment(self, index: usize) {
        self.compose.update(|draft| {
            if let Some(draft) = draft {
                if index < draft.attachments.len() {
                    draft.attachments.remove(index);
                }
            }
        });
    }

    fn open_account_form(self, account: Option<Account>) {
        let form = match account {
            Some(account) => AccountForm::from_account(&account),
            None => AccountForm::blank(),
        };
        self.account_report.set(None);
        self.account_error.set(None);
        self.account_testing.set(false);
        self.account_saving.set(false);
        self.account_form.set(Some(form));
    }

    fn close_account_form(self) {
        if self.account_testing.get() || self.account_saving.get() {
            return;
        }
        self.account_form.set(None);
        self.account_report.set(None);
        self.account_error.set(None);
    }

    async fn test_account_form(self) {
        if self.account_testing.get() || self.account_saving.get() {
            return;
        }
        let Some(form) = self.account_form.get() else { return };
        let input = match form.to_input() {
            Ok(input) => input,
            Err(error) => {
                self.account_error.set(Some(error));
                return;
            }
        };
        self.account_testing.set(true);
        self.account_error.set(None);
        self.account_report.set(None);
        match api::test_connection(&input).await {
            Ok(report) => self.account_report.set(Some(report)),
            Err(error) => self.account_error.set(Some(error)),
        }
        self.account_testing.set(false);
    }

    async fn save_account_form(self) {
        if self.account_testing.get() || self.account_saving.get() {
            return;
        }
        let Some(form) = self.account_form.get() else { return };
        let input = match form.to_input() {
            Ok(input) => input,
            Err(error) => {
                self.account_error.set(Some(error));
                return;
            }
        };
        self.account_saving.set(true);
        self.account_error.set(None);
        match api::save_account(&input).await {
            Ok(account) => {
                self.account_saving.set(false);
                self.account_form.set(None);
                self.account_report.set(None);
                self.toast.set(Some("Аккаунт сохранён.".into()));
                self.reload_accounts(Some(account.id)).await;
            }
            Err(error) => {
                self.account_saving.set(false);
                self.account_error.set(Some(error));
            }
        }
    }

    async fn delete_account_current(self) {
        if self.account_testing.get() || self.account_saving.get() {
            return;
        }
        let Some(form) = self.account_form.get() else { return };
        let Some(id) = form.id else { return };
        let label = if form.email.trim().is_empty() {
            form.name.clone()
        } else {
            form.email.clone()
        };
        if !confirm(&format!(
            "Удалить аккаунт {label}? Локальный кэш писем этого аккаунта и сохранённый пароль будут удалены. Письма на сервере не изменятся."
        )).await {
            return;
        }
        self.account_saving.set(true);
        self.account_error.set(None);
        match api::delete_account(id).await {
            Ok(()) => {
                self.account_saving.set(false);
                self.account_form.set(None);
                self.account_report.set(None);
                if self.selected_account.get() == Some(id) {
                    self.selected_account.set(None);
                }
                self.toast.set(Some("Аккаунт удалён с этого устройства.".into()));
                self.reload_accounts(None).await;
            }
            Err(error) => {
                self.account_saving.set(false);
                self.account_error.set(Some(error));
            }
        }
    }

    async fn load_drafts(self) {
        let Some(account_id) = self.selected_account.get() else {
            self.toast.set(Some("Сначала выберите аккаунт.".into()));
            return;
        };
        match api::list_drafts(account_id).await {
            Ok(list) => self.drafts.set(Some(list)),
            Err(error) => self.error.set(Some(error)),
        }
    }

    fn open_draft(self, draft: ComposeDraft) {
        self.drafts.set(None);
        self.compose_error.set(None);
        self.compose_info.set(None);
        self.compose_sending.set(false);
        self.compose.set(Some(draft));
    }

    async fn delete_draft_id(self, id: i64) {
        match api::delete_draft(id).await {
            Ok(()) => {
                if self.compose.with(|draft| draft.as_ref().and_then(|draft| draft.id) == Some(id)) {
                    self.compose.update(|draft| {
                        if let Some(draft) = draft {
                            draft.id = None;
                        }
                    });
                }
                self.load_drafts().await;
            }
            Err(error) => self.error.set(Some(error)),
        }
    }

    async fn open_external(self, url: String) {
        if let Err(error) = api::open_url(&url).await {
            self.error.set(Some(format!("Не удалось открыть ссылку: {error}")));
        }
    }

    async fn attachment_action(self, id: i64, save: bool) {
        let result = if save {
            api::save_attachment(id).await
        } else {
            api::open_attachment(id).await
        };
        match result {
            Ok(outcome) => {
                if !outcome.message.is_empty() {
                    self.toast.set(Some(outcome.message));
                }
            }
            Err(error) => self.error.set(Some(error)),
        }
    }

    fn merge_mcp_approvals(self, incoming: Vec<api::ApprovalView>) {
        let mut current = self.mcp_approvals.get_untracked();
        for view in incoming {
            if let Some(existing) = current.iter_mut().find(|item| item.id == view.id) {
                *existing = view;
            } else {
                current.push(view);
            }
        }
        current.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let has_pending = !current.is_empty();
        self.mcp_approvals.set(current);
        if has_pending {
            focus_mcp_reject_button();
        }
    }

    fn remove_mcp_approval(self, id: &str) {
        self.mcp_approvals
            .update(|items| items.retain(|item| item.id != id));
        if self.mcp_approvals.with(|items| !items.is_empty()) {
            focus_mcp_reject_button();
        }
    }

    fn apply_mcp_event(self, event: api::McpApprovalEvent) {
        match event {
            api::McpApprovalEvent::Request { request } => {
                self.merge_mcp_approvals(vec![request]);
            }
            api::McpApprovalEvent::Resolved { approval_id } => {
                self.remove_mcp_approval(&approval_id);
            }
        }
    }

    async fn decide_mcp_approval(self, id: String, approve: bool) {
        if self.mcp_deciding.get().is_some() {
            return;
        }
        if !self
            .mcp_approvals
            .with(|items| items.iter().any(|item| item.id == id))
        {
            return;
        }
        self.mcp_deciding.set(Some(id.clone()));
        let result = api::mcp_decide_approval(&id, approve).await;
        self.mcp_deciding.set(None);
        match result {
            Ok(status) => {
                self.remove_mcp_approval(&id);
                let message = status.message.clone();
                let error = status.error.clone();
                match status.status.as_str() {
                    "completed" => {
                        self.toast.set(Some(message));
                        self.reload_after_mcp(&status.kind).await;
                    }
                    "failed" => {
                        self.error.set(Some(format!(
                            "MCP: действие «{}» не выполнено: {}",
                            status.title,
                            error.unwrap_or_else(|| message.clone())
                        )));
                        self.toast.set(Some(message));
                    }
                    "rejected" | "expired" => {
                        self.toast.set(Some(message));
                    }
                    _ => {}
                }
            }
            Err(error) => {
                self.error
                    .set(Some(format!("MCP: не удалось получить решение: {error}")));
                if let Ok(items) = api::mcp_pending_approvals().await {
                    self.merge_mcp_approvals(items);
                }
            }
        }
    }

    async fn reload_after_mcp(self, kind: &str) {
        let Some(account_id) = self.selected_account.get() else { return };
        if let Ok(folders) = api::list_folders(account_id).await {
            self.folders.set(folders);
        }
        if let Some(detail) = self.selected_message.get() {
            let id = detail.message.id;
            let allow_remote_images = detail.allow_remote_images;
            match api::get_message(id, allow_remote_images).await {
                Ok(updated) => {
                    let still_selected = self
                        .selected_message
                        .with(|current| current.as_ref().is_some_and(|item| item.message.id == id));
                    if still_selected {
                        self.selected_message.set(Some(updated));
                    }
                }
                Err(_) => {
                    let still_selected = self
                        .selected_message
                        .with(|current| current.as_ref().is_some_and(|item| item.message.id == id));
                    if still_selected {
                        self.selected_message.set(None);
                        self.view.set("list");
                    }
                }
            }
        }
        if self.selected_folder.get().is_some() {
            self.load_messages_n(PAGE).await;
        }
        if self.drafts.get().is_some() {
            if let Ok(list) = api::list_drafts(account_id).await {
                self.drafts.set(Some(list));
            }
        }
        if matches!(kind, "send_mail" | "delete_draft") {
            if let Some(compose_id) = self
                .compose
                .with(|draft| draft.as_ref().and_then(|draft| draft.id))
            {
                if let Ok(list) = api::list_drafts(account_id).await {
                    if !list.iter().any(|draft| draft.id == Some(compose_id)) {
                        self.compose.update(|draft| {
                            if let Some(draft) = draft {
                                draft.id = None;
                            }
                        });
                        self.compose_info.set(Some(
                            "Черновик был отправлен или удалён. Текст остался в редакторе как новая заготовка."
                                .into(),
                        ));
                    }
                }
            }
        }
    }

    fn toggle_theme(self) {
        let next = if self.theme.get() == "dark" { "light" } else { "dark" };
        self.theme.set(next.to_string());
        save_theme(next);
    }
}

// ───────────────────────────── application shell ─────────────────────────────

#[component]
pub fn App() -> impl IntoView {
    let ui = Ui::new();
    ui.bootstrap();
    spawn_local(async move {
        let _ = api::listen_background_sync(move |outcome| {
            spawn_local(async move { ui.apply_background_sync(outcome).await });
        })
        .await;
    });
    spawn_local(async move {
        let event_ui = ui;
        if let Err(error) = api::listen_mcp_approvals(move |event| {
            event_ui.apply_mcp_event(event);
        })
        .await
        {
            ui.error
                .set(Some(format!("Не удалось подключить подтверждения MCP: {error}")));
        }
        match api::mcp_pending_approvals().await {
            Ok(items) => ui.merge_mcp_approvals(items),
            Err(error) => ui
                .error
                .set(Some(format!("Не удалось загрузить подтверждения MCP: {error}"))),
        }
    });

    // Desktop shortcuts. Plain letters are ignored while an input is focused or
    // an overlay is open; Escape only dismisses the top-most layer.
    let hotkeys = window_event_listener(leptos::ev::keydown, move |event| {
        let key = event.key();
        // A pending MCP mutation is a blocking security decision. Escape must
        // not dismiss it (only the Отклонить/Подтвердить buttons decide), and
        // no shortcut may act on the mailbox underneath.
        if ui.mcp_approvals.with(|items| !items.is_empty()) {
            if key == "Escape" {
                event.prevent_default();
            }
            return;
        }
        if ui.compose.get().is_some()
            || ui.account_form.get().is_some()
            || ui.settings_draft.get().is_some()
            || ui.drafts.get().is_some()
        {
            if key == "Escape" && ui.close_top_layer() {
                event.prevent_default();
            }
            return;
        }

        let active_tag = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.active_element())
            .map(|element| element.tag_name())
            .unwrap_or_default();
        let typing = matches!(active_tag.as_str(), "INPUT" | "TEXTAREA" | "SELECT");

        if key == "Escape" {
            if !typing && (ui.view.get() == "reader" || ui.selected_message.get().is_some()) {
                ui.leave_reader();
            }
            return;
        }
        if typing || event.ctrl_key() || event.meta_key() || event.alt_key() {
            return;
        }

        match key.as_str() {
            "j" | "k" => {
                let forward = key == "j";
                let target = ui.messages.with(|messages| {
                    if messages.is_empty() {
                        return None;
                    }
                    if let Some(index) = ui
                        .selected_message
                        .get()
                        .map(|detail| detail.message.id)
                        .and_then(|id| messages.iter().position(|message| message.id == id))
                    {
                        if forward {
                            messages.get(index + 1).map(|message| message.id)
                        } else {
                            index.checked_sub(1).and_then(|previous| messages.get(previous).map(|message| message.id))
                        }
                    } else if forward {
                        messages.first().map(|message| message.id)
                    } else {
                        messages.last().map(|message| message.id)
                    }
                });
                if let Some(id) = target {
                    ui.open_message_default(id);
                }
                event.prevent_default();
            }
            "c" => {
                if ui.selected_account.get().is_some() {
                    ui.open_compose("new", None);
                    event.prevent_default();
                }
            }
            "r" => {
                if let Some(detail) = ui.selected_message.get() {
                    ui.open_compose("reply", Some(detail.message.id));
                    event.prevent_default();
                }
            }
            "s" => {
                if let Some(detail) = ui.selected_message.get() {
                    spawn_local(async move { ui.toggle_star(detail.message.id).await });
                    event.prevent_default();
                }
            }
            "u" => {
                if ui.selected_message.get().is_some() {
                    spawn_local(async move { ui.toggle_read_current().await });
                    event.prevent_default();
                }
            }
            "/" => {
                if let Some(input) = web_sys::window()
                    .and_then(|window| window.document())
                    .and_then(|document| document.get_element_by_id("mail-search"))
                    .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    let _ = input.focus();
                    event.prevent_default();
                }
            }
            _ => {}
        }
    });
    on_cleanup(move || hotkeys.remove());

    // Android's system/gesture Back calls this synchronous bridge from
    // MainActivity. A `true` result means the event was consumed; at the root
    // the native side keeps the task alive in the background.
    let back_handler = Closure::<dyn Fn() -> bool>::new(move || ui.handle_back());
    if let Some(window) = web_sys::window() {
        let window: js_sys::Object = window.into();
        let _ = js_sys::Reflect::set(
            window.as_ref(),
            &JsValue::from_str("__neunHandleBack"),
            back_handler.as_ref(),
        );
        back_handler.forget();
    }

    let inset_sync = Closure::<dyn Fn()>::new(move || sync_native_status_bar_inset());
    if let Some(window) = web_sys::window() {
        let _ = window.add_event_listener_with_callback("resize", inset_sync.as_ref().unchecked_ref());
        let _ =
            window.add_event_listener_with_callback("orientationchange", inset_sync.as_ref().unchecked_ref());
    }
    sync_native_status_bar_inset();
    inset_sync.forget();

    view! {
        <div
            class="app"
            data-view=move || ui.view.get()
            data-theme=move || ui.theme.get()
        >
            <Topbar ui />
            {move || match ui.error.get() {
                Some(error) => view! {
                    <div class="banner error" role="alert">
                        <span>{error}</span>
                        <button class="banner-close" aria-label="Закрыть сообщение" on:click=move |_| ui.error.set(None)>"×"</button>
                    </div>
                }.into_any(),
                None => ().into_any(),
            }}
            {move || {
                if ui.accounts.get().is_empty() {
                    view! { <Onboarding ui /> }.into_any()
                } else {
                    view! {
                        <main class="workspace">
                            <FolderPane ui />
                            <ListPane ui />
                            <ReaderPane ui />
                        </main>
                    }.into_any()
                }
            }}
            <Show when=move || ui.account_form.get().is_some()>
                <AccountModal ui />
            </Show>
            <Show when=move || ui.settings_draft.get().is_some()>
                <GeneralSettingsModal ui />
            </Show>
            <Show when=move || ui.compose.get().is_some()>
                <ComposeOverlay ui />
            </Show>
            <Show when=move || ui.drafts.get().is_some()>
                <DraftsOverlay ui />
            </Show>
            <Show when=move || ui.mcp_approvals.with(|items| !items.is_empty())>
                <McpApprovalModal ui />
            </Show>
            {move || match ui.toast.get() {
                Some(message) => view! {
                    <div class="toast" role="status">
                        <span>{message}</span>
                        <button class="toast-close" aria-label="Скрыть уведомление" on:click=move |_| ui.toast.set(None)>"×"</button>
                    </div>
                }.into_any(),
                None => ().into_any(),
            }}
        </div>
    }
}

#[component]
fn Topbar(ui: Ui) -> impl IntoView {
    let account_label = move || {
        ui.accounts.with(|accounts| {
            ui.selected_account
                .get()
                .and_then(|id| accounts.iter().find(|account| account.id == id))
                .map(|account| {
                    if account.name.trim().is_empty() {
                        account.email.clone()
                    } else {
                        account.name.clone()
                    }
                })
                .unwrap_or_default()
        })
    };
    view! {
        <header class="topbar">
            <div class="brand">
                <span class="brand-mark">"✉"</span>
                <span class="brand-name">"NEUN "<b>"Mail"</b></span>
            </div>
            <span class="topbar-account">{account_label}</span>
            <div class="topbar-actions">
                <button
                    class="btn ghost"
                    title="Обновить текущую папку"
                    disabled=move || ui.syncing.get()
                        || ui.selected_account.get().is_none()
                        || ui.selected_folder.get().is_none()
                    on:click=move |_| spawn_local(async move { ui.refresh().await })
                >
                    <span class="spin" class:spinning=move || ui.syncing.get()>"↻"</span>
                    <span class="hide-mobile">"Обновить"</span>
                </button>
                <button
                    class="btn primary"
                    disabled=move || ui.selected_account.get().is_none()
                    on:click=move |_| ui.open_compose("new", None)
                >
                    <span>"✎"</span>
                    <span class="hide-mobile">"Написать"</span>
                </button>
                <button
                    class="btn ghost icon-only"
                    title="Настройки"
                    aria-label="Настройки"
                    on:click=move |_| ui.open_general_settings()
                >"⚙"</button>
                <button
                    class="btn ghost icon-only"
                    title="Переключить тему"
                    aria-label="Переключить тему"
                    on:click=move |_| ui.toggle_theme()
                >
                    {move || if ui.theme.get() == "dark" { "☀" } else { "☾" }}
                </button>
            </div>
        </header>
    }
}

#[component]
fn Onboarding(ui: Ui) -> impl IntoView {
    view! {
        <main class="onboarding">
            <section class="welcome-card">
                <div class="welcome-mark">"✉"</div>
                <p class="eyebrow">"NEUN MAIL · MVP"</p>
                <h1>"Почта без лишнего шума"</h1>
                <p class="welcome-lead">
                    "Лёгкий кроссплатформенный клиент для IMAP/SMTP. Без рекламы, аналитики и лишних аккаунтов — ваш почтовый ящик остаётся вашим."
                </p>
                <div class="feature-grid">
                    <div class="feature"><span>"01"</span><strong>"IMAP / SMTP"</strong><small>"Любой ящик с паролем приложения: TLS или STARTTLS."</small></div>
                    <div class="feature"><span>"02"</span><strong>"Локальный кэш"</strong><small>"Письма сохраняются в SQLite на устройстве и открываются без сети."</small></div>
                    <div class="feature"><span>"03"</span><strong>"Безопасный просмотр"</strong><small>"HTML очищается, внешние изображения загружаются только с вашего разрешения."</small></div>
                </div>
                <button class="btn primary big" on:click=move |_| ui.open_account_form(None)>
                    "＋ Добавить аккаунт"
                </button>
                <p class="fine-print">
                    "Пароль хранится в защищённом хранилище ОС. NEUN Mail не отправляет данные третьим лицам."
                </p>
            </section>
        </main>
    }
}

// ───────────────────────────── folders pane ─────────────────────────────

#[component]
fn FolderPane(ui: Ui) -> impl IntoView {
    let folder_count = move || ui.folders.with(|folders| folders.iter().filter(|folder| folder.selectable).count());
    view! {
        <aside class="pane pane-folders">
            <div class="side-head">
                <span class="section-label">"АККАУНТЫ"</span>
                <button
                    class="icon-btn"
                    title="Добавить аккаунт"
                    aria-label="Добавить аккаунт"
                    on:click=move |_| ui.open_account_form(None)
                >"＋"</button>
            </div>
            <div class="accounts">
                <For
                    each=move || ui.accounts.get()
                    key=|account| account.id
                    children=move |account| {
                        let id = account.id;
                        let name = account.name.clone();
                        let email = account.email.clone();
                        let display = if name.trim().is_empty() { email.clone() } else { name.clone() };
                        let avatar = initials(&name, &email);
                        let for_settings = account.clone();
                        view! {
                            <div class="account-row" class:active=move || ui.selected_account.get() == Some(id)>
                                <button
                                    class="account-main"
                                    title=email.clone()
                                    on:click=move |_| ui.select_account(id)
                                >
                                    <span class="avatar">{avatar}</span>
                                    <span class="account-text">
                                        <strong>{display}</strong>
                                        <small>{email.clone()}</small>
                                    </span>
                                </button>
                                <button
                                    class="icon-btn"
                                    title="Настройки аккаунта"
                                    aria-label="Настройки аккаунта"
                                    on:click=move |_| ui.open_account_form(Some(for_settings.clone()))
                                >"⚙"</button>
                            </div>
                        }
                    }
                />
            </div>
            <div class="side-block">
                <button class="btn subtle wide" on:click=move |_| ui.open_account_form(None)>
                    "＋ Добавить аккаунт"
                </button>
                <button
                    class="btn subtle wide"
                    title="Локальные, ещё не отправленные черновики"
                    on:click=move |_| spawn_local(async move { ui.load_drafts().await })
                >"📝 Черновики"</button>
                <button
                    class="btn subtle wide"
                    title="Внешние изображения, уведомления, автоопрос и работа в трее"
                    on:click=move |_| ui.open_general_settings()
                >"⚙ Настройки"</button>
            </div>
            <div class="side-head folders-head">
                <span class="section-label">"ПАПКИ"</span>
                <span class="count-pill">{folder_count}</span>
            </div>
            <Show when=move || ui.syncing.get()>
                <div class="sync-hint">
                    <span class="spin spinning">"↻"</span>
                    " Синхронизация…"
                </div>
            </Show>
            <div class="folders">
                <For
                    each={move || ui.folders.get().into_iter().filter(|folder| folder.selectable).collect::<Vec<_>>()}
                    // A folder row captures its badge values in `children`. Keying only by
                    // the stable folder name leaves those values stale after sync/delete;
                    // include the counts so the row is rebuilt when they change.
                    key=|folder| (folder.name.clone(), folder.unread_count, folder.total_count)
                    children=move |folder| {
                        let name = folder.name.clone();
                        let name_for_class = name.clone();
                        let name_for_click = name.clone();
                        let for_title = folder.display_name.clone();
                        let display = if folder.display_name.trim().is_empty() { name.clone() } else { folder.display_name.clone() };
                        let icon = folder_icon(&folder.special_use);
                        let unread = folder.unread_count;
                        let total = folder.total_count;
                        view! {
                            <button
                                class="folder-row"
                                class:active=move || ui.selected_folder.get().as_deref() == Some(name_for_class.as_str())
                                title=for_title
                                on:click=move |_| ui.select_folder(name_for_click.clone())
                            >
                                <span class="folder-ico">{icon}</span>
                                <span class="folder-name">{shorten(&display, 26)}</span>
                                <Show when=move || (unread > 0)>
                                    <span class="badge">{unread}</span>
                                </Show>
                                <Show when=move || (unread == 0 && total > 0)>
                                    <span class="folder-count">{total}</span>
                                </Show>
                            </button>
                        }
                    }
                />
                <Show when=move || ui.folders.get().iter().all(|folder| !folder.selectable)>
                    <div class="side-note">"Папок пока нет. Нажмите «Обновить»."</div>
                </Show>
            </div>
        </aside>
    }
}

// ───────────────────────────── message list ─────────────────────────────

#[component]
fn ListPane(ui: Ui) -> impl IntoView {
    let title = move || {
        ui.selected_folder.with(|selected| {
            selected.as_ref().and_then(|name| {
                ui.folders.with(|folders| {
                    folders
                        .iter()
                        .find(|folder| &folder.name == name)
                        .map(|folder| {
                            if folder.display_name.trim().is_empty() {
                                folder.name.clone()
                            } else {
                                folder.display_name.clone()
                            }
                        })
                })
            })
        })
        .unwrap_or_else(|| "Письма".into())
    };
    let count_label = move || {
        let total = ui.total_messages.get();
        if !ui.search_query.get().trim().is_empty() {
            format!("Найдено: {total}")
        } else if total == 0 {
            "Писем нет".into()
        } else {
            format!("Писем: {total}")
        }
    };
    view! {
        <section class="pane pane-list">
            <div class="pane-head">
                <button
                    class="btn ghost mobile-back"
                    title="К папкам"
                    aria-label="К папкам"
                    on:click=move |_| ui.view.set("folders")
                >"← Назад"</button>
                <div class="pane-head-text">
                    <h2>{title}</h2>
                    <small>{count_label}</small>
                </div>
            </div>
            <div class="search-row">
                <input
                    id="mail-search"
                    class="search-input"
                    type="search"
                    placeholder="Поиск по загруженным письмам"
                    prop:value=move || ui.search_input.get()
                    on:input=move |event| ui.search_input.set(target_value(&event))
                    on:keydown=move |event| {
                        if event.key() == "Enter" {
                            spawn_local(async move { ui.search_now().await });
                        }
                    }
                />
                <button
                    class="btn subtle"
                    on:click=move |_| spawn_local(async move { ui.search_now().await })
                >"Найти"</button>
            </div>
            <Show when=move || !ui.search_query.get().trim().is_empty()>
                <div class="search-note">
                    "Результаты по запросу «"{move || ui.search_query.get()}"»."
                    <button
                        class="link-btn"
                        on:click=move |_| spawn_local(async move { ui.clear_search().await })
                    >"Сбросить"</button>
                </div>
            </Show>
            <div class="mail-list">
                <Show when=move || ui.list_loading.get()>
                    <div class="loading">"Загружаем письма…"</div>
                </Show>
                <Show when=move || !ui.list_loading.get() && ui.messages.get().is_empty()>
                    <div class="empty">
                        <div class="empty-art">"📭"</div>
                        <h3>
                            {move || if ui.search_query.get().trim().is_empty() {
                                "В папке пока нет писем"
                            } else {
                                "Ничего не найдено"
                            }}
                        </h3>
                        <p>
                            {move || if ui.search_query.get().trim().is_empty() {
                                "Нажмите «Обновить», чтобы проверить почту на сервере."
                            } else {
                                "Попробуйте изменить запрос. Поиск идёт по уже загруженным письмам."
                            }}
                        </p>
                        <Show when=move || ui.search_query.get().trim().is_empty()>
                            <button
                                class="btn subtle"
                                on:click=move |_| spawn_local(async move { ui.refresh().await })
                            >"Обновить"</button>
                        </Show>
                    </div>
                </Show>
                <For
                    each=move || ui.messages.get()
                    key=|message| message.id
                    children=move |message| {
                        let id = message.id;
                        let sender = sender_label(&message.sender_name, &message.sender_email);
                        let subject = subject_label(&message.subject);
                        let preview = shorten(message.preview.trim(), 130);
                        let date = format_list_date(message.date_ts);
                        let has_attachment = message.has_attachments;
                        view! {
                            <div
                                class="mail-row"
                                class:unread=move || ui.messages.with(|messages| {
                                    messages.iter().find(|item| item.id == id).is_some_and(|item| !item.is_read)
                                })
                            >
                                <button
                                    class="mail-open"
                                    on:click=move |_| ui.open_message_default(id)
                                >
                                    <span class="mail-top">
                                        <span class="mail-sender">{sender}</span>
                                        <span class="mail-date">{date}</span>
                                    </span>
                                    <span class="mail-subject">{subject}</span>
                                    <span class="mail-preview">{preview}</span>
                                </button>
                                <div class="mail-tags">
                                    <Show when=move || has_attachment>
                                        <span class="attach-mark" title="Есть вложения">"📎"</span>
                                    </Show>
                                    <button
                                        class="star-btn"
                                        class:on=move || ui.messages.with(|messages| {
                                            messages.iter().find(|item| item.id == id).is_some_and(|item| item.is_starred)
                                        })
                                        title="Отметить звездой"
                                        aria-label="Отметить звездой"
                                        on:click=move |_| spawn_local(async move { ui.toggle_star(id).await })
                                    >
                                        {move || if ui.messages.with(|messages| {
                                            messages.iter().find(|item| item.id == id).is_some_and(|item| item.is_starred)
                                        }) { "★" } else { "☆" }}
                                    </button>
                                </div>
                            </div>
                        }
                    }
                />
            </div>
            <Show when=move || ui.can_load_more()>
                <button
                    class="load-more"
                    disabled=move || ui.loading_more.get()
                    on:click=move |_| spawn_local(async move { ui.load_more().await })
                >
                    {move || if ui.loading_more.get() { "Загружаем…" } else { "Показать ещё" }}
                </button>
            </Show>
        </section>
    }
}

// ───────────────────────────── reading pane ─────────────────────────────

#[component]
fn ReaderPane(ui: Ui) -> impl IntoView {
    view! {
        <section class="pane pane-reader">
            <div class="reader-mobile-nav">
                <button
                    class="btn ghost mobile-back"
                    title="Назад к письмам"
                    aria-label="Назад к письмам"
                    on:click=move |_| ui.leave_reader()
                >"← Назад"</button>
            </div>
            <Show when=move || ui.detail_loading.get()>
                <div class="reader-loading"><span class="spin spinning">"↻"</span>" Открываем письмо…"</div>
            </Show>
            {move || {
                let Some(detail) = ui.selected_message.get() else {
                    return view! {
                        <div class="reader-empty">
                            <div class="empty-art">"✉"</div>
                            <h2>"Выберите письмо"</h2>
                            <p>"Здесь появится содержимое письма. Внешние изображения загружаются только по вашему согласию."</p>
                        </div>
                    }.into_any();
                };
                let id = detail.message.id;
                let subject = subject_label(&detail.message.subject);
                let sender_name = sender_label(&detail.message.sender_name, &detail.message.sender_email);
                let sender_email = detail.message.sender_email.clone();
                let from_line = if sender_name.eq_ignore_ascii_case(&sender_email) {
                    sender_name.clone()
                } else {
                    format!("{sender_name} <{sender_email}>")
                };
                let avatar = initials(&detail.message.sender_name, &detail.message.sender_email);
                let date = format_full_date(detail.message.date_ts);
                let to = format_addresses(&detail.to);
                let to_view = if to.is_empty() {
                    ().into_any()
                } else {
                    view! { <div class="reader-recipients">"Кому: "{to}</div> }.into_any()
                };
                let cc = format_addresses(&detail.cc);
                let cc_view = if cc.is_empty() {
                    ().into_any()
                } else {
                    view! { <div class="reader-recipients">"Копия: "{cc}</div> }.into_any()
                };
                let has_html = !detail.body_html.trim().is_empty();
                let has_text = !detail.body_text.trim().is_empty();
                let blocked = detail.remote_images_blocked;
                let remote_allowed = detail.allow_remote_images;
                let current_folder = detail.message.folder.clone();
                let current_folder_for_move = current_folder.clone();
                view! {
                    <div class="reader-scroll">
                        <div class="reader-head">
                            <p class="eyebrow">"ПИСЬМО"</p>
                            <h1 class="reader-subject">{subject}</h1>
                            <div class="reader-meta">
                                <span class="avatar">{avatar}</span>
                                <div class="reader-meta-text">
                                    <div class="reader-from">{from_line}</div>
                                    {to_view}
                                    {cc_view}
                                </div>
                                <div class="reader-date">{date}</div>
                            </div>
                            <div class="reader-actions">
                                <button
                                    class="btn subtle"
                                    on:click=move |_| ui.open_compose("reply", Some(id))
                                >"↩ Ответить"</button>
                                <button
                                    class="btn subtle"
                                    on:click=move |_| ui.open_compose("reply_all", Some(id))
                                >"↩↩ Ответить всем"</button>
                                <button
                                    class="btn subtle"
                                    on:click=move |_| ui.open_compose("forward", Some(id))
                                >"↪ Переслать"</button>
                                <button
                                    class="btn ghost"
                                    class:on=move || ui.selected_message.with(|item| {
                                        item.as_ref().is_some_and(|item| item.message.is_starred)
                                    })
                                    title="Отметить звездой"
                                    on:click=move |_| spawn_local(async move { ui.toggle_star(id).await })
                                >
                                    {move || if ui.selected_message.with(|item| {
                                        item.as_ref().is_some_and(|item| item.message.is_starred)
                                    }) { "★" } else { "☆" }}
                                </button>
                                <button
                                    class="btn ghost"
                                    on:click=move |_| spawn_local(async move { ui.toggle_read_current().await })
                                >
                                    {move || if ui.selected_message.with(|item| {
                                        item.as_ref().is_some_and(|item| item.message.is_read)
                                    }) { "Отметить непрочитанным" } else { "Отметить прочитанным" }}
                                </button>
                                <button
                                    class="btn danger-ghost"
                                    on:click=move |_| spawn_local(async move { ui.delete_current().await })
                                >"Удалить"</button>
                            </div>
                            <div class="move-row">
                                <label class="move-label" for="move-folder">"Переместить в"</label>
                                <select
                                    id="move-folder"
                                    class="move-select"
                                    on:change=move |event| {
                                        let target = target_value(&event);
                                        if !target.is_empty() {
                                            spawn_local(async move { ui.move_current(target).await });
                                        }
                                    }
                                >
                                    <option value="">"Выберите папку…"</option>
                                    <For
                                        each={move || ui.folders.get().into_iter()
                                            .filter(|folder| folder.selectable && folder.name != current_folder_for_move)
                                            .collect::<Vec<_>>()}
                                        key=|folder| folder.name.clone()
                                        children=move |folder| {
                                            let label = if folder.display_name.trim().is_empty() {
                                                folder.name.clone()
                                            } else {
                                                folder.display_name.clone()
                                            };
                                            view! { <option value=folder.name.clone()>{label}</option> }
                                        }
                                    />
                                </select>
                                <Show when=move || (blocked > 0)>
                                    {move || if remote_allowed {
                                        view! {
                                            <div class="remote-note">
                                                <span>"Внешние изображения включены. "</span>
                                                <span>"Часть изображений по HTTP осталась заблокирована: " {blocked} "."</span>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="remote-note">
                                                <span>"Внешних изображений заблокировано: " {blocked} ". "</span>
                                                <button
                                                    class="link-btn"
                                                    on:click=move |_| ui.open_message(id, true)
                                                >"Показать изображения"</button>
                                            </div>
                                        }.into_any()
                                    }}
                                </Show>
                            </div>
                        </div>
                        <div class="mail-toolbar">
                            <div class="seg" role="group" aria-label="Формат просмотра">
                                <button
                                    class="seg-btn"
                                    class:active=move || ui.show_html.get()
                                    disabled=!has_html
                                    on:click=move |_| ui.show_html.set(true)
                                >"HTML"</button>
                                <button
                                    class="seg-btn"
                                    class:active=move || !ui.show_html.get()
                                    disabled=!has_text
                                    on:click=move |_| ui.show_html.set(false)
                                >"Текст"</button>
                            </div>
                            <span class="mail-toolbar-note">"Скрипты и опасные элементы удалены"</span>
                        </div>
                        <div class="mail-body">
                            {move || {
                                let Some(detail) = ui.selected_message.get() else {
                                    return ().into_any();
                                };
                                if ui.show_html.get() && !detail.body_html.trim().is_empty() {
                                    let document = wrap_email_html(&detail.body_html);
                                    view! {
                                        <iframe
                                            class="mail-frame"
                                            sandbox=""
                                            srcdoc=document
                                            title="Содержимое письма"
                                        ></iframe>
                                    }.into_any()
                                } else if !detail.body_text.trim().is_empty() {
                                    view! { <pre class="plain-body">{detail.body_text}</pre> }.into_any()
                                } else {
                                    view! {
                                        <div class="empty-body">"В письме нет текста для отображения."</div>
                                    }.into_any()
                                }
                            }}
                        </div>
                        <Show when=move || !extract_links(
                            &ui.selected_message.with(|detail| detail.as_ref().map(|detail| detail.body_html.clone()).unwrap_or_default())
                        ).is_empty()>
                            <div class="mail-links">
                                <span class="links-label">"Ссылки из письма:"</span>
                                <For
                                    each=move || ui.selected_message.get().map(|detail| extract_links(&detail.body_html)).unwrap_or_default()
                                    key=|url| url.clone()
                                    children=move |url| {
                                        let label = short_url(&url);
                                        let title = url.clone();
                                        let url_for_click = url.clone();
                                        view! {
                                            <button
                                                class="link-chip"
                                                title=title
                                                on:click=move |_| {
                                                    let url = url_for_click.clone();
                                                    spawn_local(async move { ui.open_external(url).await });
                                                }
                                            >{label}</button>
                                        }
                                    }
                                />
                            </div>
                        </Show>
                        <Show when=move || ui.selected_message.with(|detail| {
                            detail.as_ref().is_some_and(|detail| !detail.attachments.is_empty())
                        })>
                            <div class="attachments">
                                <h3>"Вложения"</h3>
                                <For
                                    each=move || ui.selected_message.get().map(|detail| detail.attachments).unwrap_or_default()
                                    key=|attachment| attachment.id
                                    children=move |attachment| {
                                        let attachment_id = attachment.id;
                                        let name = attachment.name.clone();
                                        let title = name.clone();
                                        let prefix = if attachment.is_inline { "🖼 " } else { "📎 " };
                                        let size = format_size(attachment.size);
                                        view! {
                                            <div class="attachment-row">
                                                <span class="attachment-name" title=title>{format!("{prefix}{name}")}</span>
                                                <span class="attachment-size">{size}</span>
                                                <div class="attachment-actions">
                                                    <button
                                                        class="btn small"
                                                        on:click=move |_| spawn_local(async move { ui.attachment_action(attachment_id, false).await })
                                                    >"Открыть"</button>
                                                    <button
                                                        class="btn small"
                                                        on:click=move |_| spawn_local(async move { ui.attachment_action(attachment_id, true).await })
                                                    >"Сохранить"</button>
                                                </div>
                                            </div>
                                        }
                                    }
                                />
                            </div>
                        </Show>
                    </div>
                }.into_any()
            }}
        </section>
    }
}

// ───────────────────────────── account settings modal ─────────────────────────────

#[component]
fn GeneralSettingsModal(ui: Ui) -> impl IntoView {
    view! {
        <div class="overlay modal-overlay">
            <div
                class="modal-card settings-card"
                role="dialog"
                aria-modal="true"
                aria-label="Настройки"
            >
                <div class="modal-head">
                    <div>
                        <h2>"Настройки"</h2>
                        <p class="modal-sub">
                            "Внешние изображения, уведомления, автопроверка и работа приложения в фоне."
                        </p>
                    </div>
                    <button
                        class="icon-btn"
                        title="Закрыть"
                        aria-label="Закрыть"
                        disabled=move || ui.settings_saving.get()
                        on:click=move |_| ui.settings_draft.set(None)
                    >"×"</button>
                </div>

                <div class="settings-list">
                    <label class="settings-row">
                        <span class="settings-copy">
                            <strong>"Загружать внешние изображения"</strong>
                            <small>"Автоматически разрешать HTTPS-изображения при открытии писем. HTTP-изображения остаются заблокированы. Загрузка внешних изображений сообщает отправителю, что письмо открыто."</small>
                        </span>
                        <input
                            type="checkbox"
                            class="settings-toggle"
                            aria-label="Загружать внешние изображения"
                            prop:checked=move || ui.settings_draft.with(|draft| {
                                draft.as_ref().is_some_and(|draft| draft.load_remote_images)
                            })
                            on:change=move |event| {
                                let checked = target_checked(&event);
                                update_general_settings(ui, |draft| {
                                    draft.load_remote_images = checked;
                                });
                            }
                        />
                    </label>
                </div>

                <div class="form-divider settings-section-title">"Уведомления и фон"</div>
                <div class="settings-list">
                    <label class="settings-row">
                        <span class="settings-copy">
                            <strong>"Уведомления о новых письмах"</strong>
                            <small>"Показывать системное уведомление, когда фоновая проверка загрузила новое письмо."</small>
                        </span>
                        <input
                            type="checkbox"
                            class="settings-toggle"
                            aria-label="Уведомления о новых письмах"
                            prop:checked=move || ui.settings_draft.with(|draft| {
                                draft.as_ref().is_some_and(|draft| draft.notifications)
                            })
                            on:change=move |event| {
                                let checked = target_checked(&event);
                                update_general_settings(ui, |draft| draft.notifications = checked);
                            }
                        />
                    </label>
                    <label class="settings-row">
                        <span class="settings-copy">
                            <strong>"Автоматически проверять почту"</strong>
                            <small>"Опрашивать «Входящие» по таймеру, пока приложение доступно системе."</small>
                        </span>
                        <input
                            type="checkbox"
                            class="settings-toggle"
                            aria-label="Автоматически проверять почту"
                            prop:checked=move || ui.settings_draft.with(|draft| {
                                draft.as_ref().is_some_and(|draft| draft.background_sync)
                            })
                            on:change=move |event| {
                                let checked = target_checked(&event);
                                update_general_settings(ui, |draft| draft.background_sync = checked);
                            }
                        />
                    </label>
                    <label class="settings-row settings-interval">
                        <span class="settings-copy">
                            <strong>"Интервал проверки"</strong>
                            <small>"Ручная кнопка «Обновить» продолжает работать всегда."</small>
                        </span>
                        <select
                            aria-label="Интервал автоматической проверки почты"
                            disabled=move || {
                                ui.settings_saving.get()
                                    || !ui.settings_draft.with(|draft| {
                                        draft.as_ref().is_some_and(|draft| draft.background_sync)
                                    })
                            }
                            prop:value=move || {
                                ui.settings_draft
                                    .get()
                                    .map(|draft| draft.poll_interval_minutes.to_string())
                                    .unwrap_or_else(|| "1".to_string())
                            }
                            on:change=move |event| {
                                let minutes = target_value(&event).parse::<u32>().unwrap_or(1);
                                update_general_settings(ui, |draft| draft.poll_interval_minutes = minutes);
                            }
                        >
                            <option value="1">"Каждую минуту"</option>
                            <option value="5">"Каждые 5 минут"</option>
                            <option value="15">"Каждые 15 минут"</option>
                            <option value="30">"Каждые 30 минут"</option>
                        </select>
                    </label>
                </div>

                <Show when=move || ui.settings.with(|snapshot| {
                    snapshot.as_ref().is_some_and(|snapshot| !snapshot.supports_tray)
                })>
                    <p class="settings-note">
                        "На Android автопроверка работает, пока система не заморозила приложение. В фоне она может остановиться до возврата в NEUN Mail; это не серверный push. На Windows окно можно свернуть в трей, и проверка продолжится."
                    </p>
                </Show>

                <Show when=move || ui.settings.with(|snapshot| {
                    snapshot.as_ref().is_some_and(|snapshot| snapshot.supports_tray)
                })>
                    <div class="form-divider settings-section-title">"Windows · системный трей"</div>
                    <div class="settings-list">
                        <label class="settings-row">
                            <span class="settings-copy">
                                <strong>"Показывать значок в трее"</strong>
                                <small>"Значок рядом с часами. Клик открывает NEUN Mail, правая кнопка — меню."</small>
                            </span>
                            <input
                                type="checkbox"
                                class="settings-toggle"
                                aria-label="Показывать значок в трее"
                                prop:checked=move || ui.settings_draft.with(|draft| {
                                    draft.as_ref().is_some_and(|draft| draft.tray_enabled)
                                })
                                on:change=move |event| {
                                    let checked = target_checked(&event);
                                    update_general_settings(ui, |draft| {
                                        draft.tray_enabled = checked;
                                        if !checked {
                                            draft.close_to_tray = false;
                                        }
                                    });
                                }
                            />
                        </label>
                        <label class="settings-row">
                            <span class="settings-copy">
                                <strong>"Закрывать окно в трей"</strong>
                                <small>"Крестик скрывает окно, а приложение продолжает проверять почту. Выход — через меню трея."</small>
                            </span>
                            <input
                                type="checkbox"
                                class="settings-toggle"
                                aria-label="Закрывать окно в трей"
                                disabled=move || {
                                    ui.settings_saving.get()
                                        || !ui.settings_draft.with(|draft| {
                                            draft.as_ref().is_some_and(|draft| draft.tray_enabled)
                                        })
                                }
                                prop:checked=move || ui.settings_draft.with(|draft| {
                                    draft.as_ref().is_some_and(|draft| draft.close_to_tray)
                                })
                                on:change=move |event| {
                                    let checked = target_checked(&event);
                                    update_general_settings(ui, |draft| draft.close_to_tray = checked);
                                }
                            />
                        </label>
                    </div>
                </Show>

                <div class="modal-foot">
                    <p class="form-hint">"Настройки сохраняются на этом устройстве."</p>
                    <div class="foot-right">
                        <button
                            type="button"
                            class="btn ghost"
                            disabled=move || ui.settings_saving.get()
                            on:click=move |_| ui.settings_draft.set(None)
                        >"Отмена"</button>
                        <button
                            type="button"
                            class="btn primary"
                            disabled=move || ui.settings_saving.get()
                            on:click=move |_| spawn_local(async move { ui.save_general_settings().await })
                        >
                            {move || if ui.settings_saving.get() { "Сохраняю…" } else { "Сохранить" }}
                        </button>
                    </div>
                </div>
            </div>
        </div>
    }
}

#[component]
fn AccountModal(ui: Ui) -> impl IntoView {
    view! {
        <div class="overlay modal-overlay">
            <div class="modal-card account-card" role="dialog" aria-modal="true" aria-label="Настройки аккаунта">
                <div class="modal-head">
                    <div>
                        <h2>
                            {move || if ui.account_form.with(|form| form.as_ref().is_some_and(|form| form.id.is_some())) {
                                "Настройки аккаунта"
                            } else {
                                "Новый аккаунт"
                            }}
                        </h2>
                        <p class="modal-sub">"IMAP для получения писем и SMTP для отправки. Поддерживаются TLS и STARTTLS."</p>
                    </div>
                    <button
                        class="icon-btn"
                        title="Закрыть"
                        aria-label="Закрыть"
                        on:click=move |_| ui.close_account_form()
                    >"×"</button>
                </div>
                <div class="form-grid">
                    <label class="field">
                        <span>"Имя"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            placeholder="Например, Работа"
                            prop:value=move || ui.account_form.get().map(|form| form.name).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                update_account_form(ui, |form| form.name = value);
                            }
                        />
                    </label>
                    <label class="field">
                        <span>"Адрес почты"</span>
                        <input
                            type="email"
                            autocomplete="off"
                            spellcheck="false"
                            placeholder="name@example.com"
                            prop:value=move || ui.account_form.get().map(|form| form.email).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                update_account_form(ui, |form| form.email = value);
                            }
                        />
                    </label>
                    <div class="form-divider">"Входящая почта — IMAP"</div>
                    <div class="server-row">
                        <label class="field server-host">
                            <span>"Сервер"</span>
                            <input
                                type="text"
                                autocomplete="off"
                                spellcheck="false"
                                placeholder="imap.example.com"
                                prop:value=move || ui.account_form.get().map(|form| form.imap_host).unwrap_or_default()
                                on:input=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.imap_host = value);
                                }
                            />
                        </label>
                        <label class="field server-port">
                            <span>"Порт"</span>
                            <input
                                type="number"
                                min="1"
                                max="65535"
                                inputmode="numeric"
                                prop:value=move || ui.account_form.get().map(|form| form.imap_port).unwrap_or_default()
                                on:input=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.imap_port = value);
                                }
                            />
                        </label>
                        <label class="field server-security">
                            <span>"Защита"</span>
                            <select
                                prop:value=move || ui.account_form.get().map(|form| form.imap_security).unwrap_or_default()
                                on:change=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.imap_security = value);
                                }
                            >
                                <option value="tls">"TLS / SSL"</option>
                                <option value="starttls">"STARTTLS"</option>
                            </select>
                        </label>
                    </div>
                    <div class="form-divider">"Исходящая почта — SMTP"</div>
                    <div class="server-row">
                        <label class="field server-host">
                            <span>"Сервер"</span>
                            <input
                                type="text"
                                autocomplete="off"
                                spellcheck="false"
                                placeholder="smtp.example.com"
                                prop:value=move || ui.account_form.get().map(|form| form.smtp_host).unwrap_or_default()
                                on:input=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.smtp_host = value);
                                }
                            />
                        </label>
                        <label class="field server-port">
                            <span>"Порт"</span>
                            <input
                                type="number"
                                min="1"
                                max="65535"
                                inputmode="numeric"
                                prop:value=move || ui.account_form.get().map(|form| form.smtp_port).unwrap_or_default()
                                on:input=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.smtp_port = value);
                                }
                            />
                        </label>
                        <label class="field server-security">
                            <span>"Защита"</span>
                            <select
                                prop:value=move || ui.account_form.get().map(|form| form.smtp_security).unwrap_or_default()
                                on:change=move |event| {
                                    let value = target_value(&event);
                                    update_account_form(ui, |form| form.smtp_security = value);
                                }
                            >
                                <option value="tls">"TLS / SSL"</option>
                                <option value="starttls">"STARTTLS"</option>
                            </select>
                        </label>
                    </div>
                    <label class="field wide">
                        <span>"Логин"</span>
                        <input
                            type="text"
                            autocomplete="username"
                            spellcheck="false"
                            placeholder="Обычно совпадает с адресом почты"
                            prop:value=move || ui.account_form.get().map(|form| form.username).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                update_account_form(ui, |form| form.username = value);
                            }
                        />
                    </label>
                    <label class="field wide">
                        <span>"Пароль приложения"</span>
                        <input
                            type="password"
                            autocomplete="new-password"
                            placeholder=move || if ui.account_form.with(|form| form.as_ref().is_some_and(|form| form.id.is_some())) {
                                "Оставьте пустым, чтобы не менять"
                            } else {
                                "Пароль приложения, не основной пароль"
                            }
                            on:input=move |event| {
                                let value = target_value(&event);
                                update_account_form(ui, |form| form.password = value);
                            }
                        />
                    </label>
                    <p class="form-hint wide">
                        "Пароль хранится только в защищённом хранилище ОС и не записывается в базу, журналы или репозиторий. Для Gmail, Яндекс Почты и других провайдеров обычно нужен пароль приложения."
                    </p>
                </div>
                {move || match ui.account_report.get() {
                    Some(report) => {
                        let class = if report.ok { "report ok" } else { "report bad" };
                        view! {
                            <div class=class>
                                <div class="report-title">
                                    {if report.ok { "Соединение установлено" } else { "Проверка не пройдена" }}
                                </div>
                                <div>
                                    <b>"IMAP: "</b>
                                    {if report.imap_ok { "✓ " } else { "✗ " }}
                                    {report.imap_message}
                                </div>
                                <div>
                                    <b>"SMTP: "</b>
                                    {if report.smtp_ok { "✓ " } else { "✗ " }}
                                    {report.smtp_message}
                                </div>
                            </div>
                        }.into_any()
                    }
                    None => ().into_any(),
                }}
                {move || match ui.account_error.get() {
                    Some(error) => view! {
                        <div class="form-error" role="alert">{error}</div>
                    }.into_any(),
                    None => ().into_any(),
                }}
                <div class="modal-foot">
                    <Show when=move || ui.account_form.with(|form| form.as_ref().is_some_and(|form| form.id.is_some()))>
                        <button
                            class="btn danger-ghost"
                            disabled=move || ui.account_saving.get() || ui.account_testing.get()
                            on:click=move |_| spawn_local(async move { ui.delete_account_current().await })
                        >"Удалить аккаунт"</button>
                    </Show>
                    <div class="foot-right">
                        <button
                            class="btn subtle"
                            disabled=move || ui.account_testing.get() || ui.account_saving.get()
                            on:click=move |_| spawn_local(async move { ui.test_account_form().await })
                        >
                            {move || if ui.account_testing.get() { "Проверяем…" } else { "Проверить соединение" }}
                        </button>
                        <button
                            class="btn primary"
                            disabled=move || ui.account_testing.get() || ui.account_saving.get()
                            on:click=move |_| spawn_local(async move { ui.save_account_form().await })
                        >
                            {move || if ui.account_saving.get() { "Сохраняем…" } else { "Сохранить" }}
                        </button>
                    </div>
                </div>
            </div>
        </div>
    }
}

// ───────────────────────────── compose ─────────────────────────────

#[component]
fn ComposeOverlay(ui: Ui) -> impl IntoView {
    let attachments_header = move || {
        let count = ui.compose.with(|draft| draft.as_ref().map(|draft| draft.attachments.len()).unwrap_or(0));
        if count == 0 {
            "Вложения".to_string()
        } else {
            format!("Вложения · {count}")
        }
    };
    let attachments_empty = move || {
        ui.compose.with(|draft| draft.as_ref().is_some_and(|draft| draft.attachments.is_empty()))
    };
    view! {
        <div class="overlay modal-overlay compose-backdrop">
            <div class="compose-card" role="dialog" aria-modal="true" aria-label="Редактор письма">
                <header class="compose-head">
                    <div>
                        <p class="eyebrow">"РЕДАКТОР"</p>
                        <h2>
                            {move || if ui.compose.with(|draft| draft.as_ref().and_then(|draft| draft.id).is_some()) {
                                "Черновик"
                            } else {
                                "Новое письмо"
                            }}
                        </h2>
                    </div>
                    <div class="compose-head-actions">
                        <button
                            class="btn subtle"
                            on:click=move |_| spawn_local(async move { ui.load_drafts().await })
                        >"Черновики"</button>
                        <button
                            class="icon-btn"
                            title="Закрыть редактор"
                            aria-label="Закрыть редактор"
                            on:click=move |_| spawn_local(async move { ui.close_compose().await })
                        >"×"</button>
                    </div>
                </header>
                <div class="compose-fields">
                    <label class="compose-line">
                        <span>"Кому"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            placeholder="name@example.com, Имя <name@example.com>"
                            prop:value=move || ui.compose.get().map(|draft| draft.to).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                ui.compose.update(|draft| {
                                    if let Some(draft) = draft {
                                        draft.to = value;
                                    }
                                });
                            }
                        />
                    </label>
                    <label class="compose-line">
                        <span>"Копия"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            placeholder="Необязательно"
                            prop:value=move || ui.compose.get().map(|draft| draft.cc).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                ui.compose.update(|draft| {
                                    if let Some(draft) = draft {
                                        draft.cc = value;
                                    }
                                });
                            }
                        />
                    </label>
                    <label class="compose-line">
                        <span>"Скрытая копия"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            placeholder="Необязательно"
                            prop:value=move || ui.compose.get().map(|draft| draft.bcc).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                ui.compose.update(|draft| {
                                    if let Some(draft) = draft {
                                        draft.bcc = value;
                                    }
                                });
                            }
                        />
                    </label>
                    <label class="compose-line subject-line">
                        <span>"Тема"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            placeholder="Тема письма"
                            prop:value=move || ui.compose.get().map(|draft| draft.subject).unwrap_or_default()
                            on:input=move |event| {
                                let value = target_value(&event);
                                ui.compose.update(|draft| {
                                    if let Some(draft) = draft {
                                        draft.subject = value;
                                    }
                                });
                            }
                        />
                    </label>
                </div>
                <div class="compose-editor">
                    <textarea
                        class="compose-text"
                        placeholder="Текст письма…"
                        prop:value=move || ui.compose.get().map(|draft| draft.text_body).unwrap_or_default()
                        on:input=move |event| {
                            let value = target_value(&event);
                            ui.compose.update(|draft| {
                                if let Some(draft) = draft {
                                    draft.text_body = value;
                                }
                            });
                        }
                    ></textarea>
                </div>
                <div class="compose-attachments">
                    <div class="attachments-head">
                        <span class="section-label">{attachments_header}</span>
                        <button
                            class="btn small"
                            disabled=move || ui.compose_busy.get() || ui.compose_sending.get()
                            on:click=move |_| spawn_local(async move { ui.pick_attachments().await })
                        >
                            {move || if ui.compose_busy.get() && !ui.compose_sending.get() { "Выбор файлов…" } else { "＋ Прикрепить файл" }}
                        </button>
                    </div>
                    <Show when=attachments_empty>
                        <div class="muted small">
                            "Файлы до 25 МБ каждый, суммарно до 40 МБ. Вложения хранятся в локальном кэше до отправки."
                        </div>
                    </Show>
                    <For
                        each=move || ui.compose.get().map(|draft| draft.attachments.into_iter().enumerate().collect::<Vec<_>>()).unwrap_or_default()
                        key=|(index, attachment)| (*index, attachment.name.clone())
                        children=move |(index, attachment)| {
                            let name = attachment.name.clone();
                            let size = format_size(attachment.size);
                            view! {
                                <div class="compose-attachment">
                                    <span class="attachment-name" title=name.clone()>"📎 "{name.clone()}</span>
                                    <span class="attachment-size">{size}</span>
                                    <button
                                        class="icon-btn"
                                        title="Убрать вложение"
                                        aria-label="Убрать вложение"
                                        on:click=move |_| ui.remove_attachment(index)
                                    >"×"</button>
                                </div>
                            }
                        }
                    />
                </div>
                {move || match ui.compose_error.get() {
                    Some(error) => view! {
                        <div class="form-error compose-message" role="alert">{error}</div>
                    }.into_any(),
                    None => ().into_any(),
                }}
                {move || match ui.compose_info.get() {
                    Some(info) => view! {
                        <div class="form-info compose-message" role="status">{info}</div>
                    }.into_any(),
                    None => ().into_any(),
                }}
                <footer class="compose-foot">
                    <button
                        class="btn ghost"
                        disabled=move || ui.compose_sending.get()
                        on:click=move |_| spawn_local(async move { ui.close_compose().await })
                    >"Отмена"</button>
                    <button
                        class="btn subtle"
                        disabled=move || ui.compose_busy.get() || ui.compose_sending.get()
                        on:click=move |_| spawn_local(async move { ui.save_compose_draft(false).await })
                    >"Сохранить черновик"</button>
                    <button
                        class="btn primary"
                        disabled=move || ui.compose_busy.get() || ui.compose_sending.get()
                        on:click=move |_| spawn_local(async move { ui.send_compose().await })
                    >
                        {move || if ui.compose_sending.get() { "Отправляем…" } else { "Отправить" }}
                    </button>
                </footer>
            </div>
        </div>
    }
}

// ───────────────────────────── local drafts ─────────────────────────────

#[component]
fn DraftsOverlay(ui: Ui) -> impl IntoView {
    view! {
        <div class="overlay modal-overlay">
            <div class="modal-card drafts-card" role="dialog" aria-modal="true" aria-label="Черновики">
                <div class="modal-head">
                    <div>
                        <h2>"Черновики"</h2>
                        <p class="modal-sub">"Хранятся локально на этом устройстве. В серверную папку «Черновики» не загружаются."</p>
                    </div>
                    <button
                        class="icon-btn"
                        title="Закрыть"
                        aria-label="Закрыть"
                        on:click=move |_| ui.drafts.set(None)
                    >"×"</button>
                </div>
                {move || match ui.drafts.get() {
                    Some(list) if list.is_empty() => view! {
                        <div class="empty small">
                            <div class="empty-art">"📝"</div>
                            <h3>"Сохранённых черновиков пока нет"</h3>
                            <p>"Черновик можно сохранить из редактора письма."</p>
                        </div>
                    }.into_any(),
                    Some(_) => view! {
                        <div class="drafts-list">
                            <For
                                each=move || ui.drafts.get().unwrap_or_default()
                                key=|draft| draft.id.unwrap_or(0)
                                children=move |draft| {
                                    let id = draft.id;
                                    let title = subject_label(&draft.subject);
                                    let recipient = if draft.to.trim().is_empty() {
                                        "Получатель не указан".to_string()
                                    } else {
                                        shorten(draft.to.trim(), 70)
                                    };
                                    let date = format_full_date(draft.updated_at);
                                    let for_open = draft.clone();
                                    view! {
                                        <div class="draft-row">
                                            <button
                                                class="draft-open"
                                                on:click=move |_| ui.open_draft(for_open.clone())
                                            >
                                                <strong>{title}</strong>
                                                <small>"Кому: "{recipient}</small>
                                                <span class="draft-date">{date}</span>
                                            </button>
                                            <Show when=move || id.is_some()>
                                                <button
                                                    class="icon-btn danger-hover"
                                                    title="Удалить черновик"
                                                    aria-label="Удалить черновик"
                                                    on:click=move |_| {
                                                        if let Some(id) = id {
                                                            spawn_local(async move { ui.delete_draft_id(id).await });
                                                        }
                                                    }
                                                >"🗑"</button>
                                            </Show>
                                        </div>
                                    }
                                }
                            />
                        </div>
                    }.into_any(),
                    None => ().into_any(),
                }}
            </div>
        </div>
    }
}

// ───────────────────────────── MCP approvals ─────────────────────────────

#[component]
fn McpApprovalModal(ui: Ui) -> impl IntoView {
    view! {
        <div class="overlay modal-overlay approval-overlay">
            {move || {
                let Some(view_data) = ui.mcp_approvals.with(|items| items.first().cloned()) else {
                    return ().into_any();
                };
                let reject_id = view_data.id.clone();
                let approve_id = view_data.id.clone();
                let busy = ui.mcp_deciding.get().is_some();
                let pending_count = ui.mcp_approvals.with(|items| items.len());
                let title = view_data.title.clone();
                let summary = view_data.summary.clone();
                let warning = view_data.warning.clone();
                let fields = view_data
                    .fields
                    .into_iter()
                    .enumerate()
                    .collect::<Vec<_>>();
                view! {
                    <div
                        class="modal-card approval-card"
                        role="alertdialog"
                        aria-modal="true"
                        aria-labelledby="mcp-approval-title"
                        aria-describedby="mcp-approval-summary"
                    >
                        <div class="modal-head">
                            <div>
                                <div class="approval-kicker">"NEUN Mail · внешний запрос по MCP"</div>
                                <h2 id="mcp-approval-title">{title}</h2>
                                <p id="mcp-approval-summary" class="modal-sub">{summary}</p>
                            </div>
                        </div>
                        {if pending_count > 1 {
                            view! {
                                <p class="approval-queue">
                                    {format!("Ожидает решений: {pending_count}. Сейчас показан первый запрос.")}
                                </p>
                            }.into_any()
                        } else {
                            ().into_any()
                        }}
                        {match warning {
                            Some(text) => view! {
                                <div class="approval-warning" role="alert">{text}</div>
                            }.into_any(),
                            None => ().into_any(),
                        }}
                        <div class="approval-fields" aria-label="Содержимое запроса">
                            <For
                                each=move || fields.clone()
                                key=|(index, _)| *index
                                children=move |(_, item)| view! {
                                    <div class="approval-field">
                                        <span class="approval-field-label">{item.label}</span>
                                        <span class="approval-field-value">{item.value}</span>
                                    </div>
                                }
                            />
                        </div>
                        <div class="modal-foot approval-foot">
                            <p class="form-hint">
                                "Действие выполняется только после «Подтвердить». Закрыть запрос без решения нельзя; без ответа он истечёт."
                            </p>
                            <div class="foot-right">
                                <button
                                    id="mcp-approval-reject"
                                    type="button"
                                    class="btn ghost"
                                    disabled=move || busy
                                    on:click=move |_| {
                                        let id = reject_id.clone();
                                        spawn_local(async move { ui.decide_mcp_approval(id, false).await });
                                    }
                                >
                                    {if busy { "Ожидайте…" } else { "Отклонить" }}
                                </button>
                                <button
                                    type="button"
                                    class="btn primary"
                                    disabled=move || busy
                                    on:click=move |_| {
                                        let id = approve_id.clone();
                                        spawn_local(async move { ui.decide_mcp_approval(id, true).await });
                                    }
                                >
                                    {if busy { "Выполняю…" } else { "Подтвердить" }}
                                </button>
                            </div>
                        </div>
                    </div>
                }.into_any()
            }}
        </div>
    }
}
