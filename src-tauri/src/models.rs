use serde::{Deserialize, Serialize};

pub const MAX_FETCH_PAGE: usize = 100;
pub const DEFAULT_FETCH_PAGE: usize = 40;

fn default_page() -> usize {
    DEFAULT_FETCH_PAGE
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    pub email: String,
    pub imap_host: String,
    pub imap_port: u16,
    /// "tls" (implicit) or "starttls". Plaintext IMAP is intentionally unsupported.
    pub imap_security: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// "tls" (implicit) or "starttls". Plaintext SMTP is intentionally unsupported.
    pub smtp_security: String,
    pub username: String,
    /// Never persisted in SQLite. `None` on edit means "keep the saved secret".
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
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

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMeta {
    pub id: i64,
    pub name: String,
    pub content_type: String,
    pub size: i64,
    pub is_inline: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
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
    /// HTML after sanitization. The raw MIME body never goes to the WebView.
    pub body_html: String,
    pub remote_images_blocked: u32,
    pub allow_remote_images: bool,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<MessageSummary>,
    pub total: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachment {
    pub name: String,
    pub size: i64,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub attachment_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComposeDraft {
    #[serde(default)]
    pub id: Option<i64>,
    pub account_id: i64,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub text_body: String,
    #[serde(default)]
    pub in_reply_to: String,
    #[serde(default)]
    pub references: String,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    #[serde(default)]
    pub draft_id: Option<i64>,
    pub account_id: i64,
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    pub subject: String,
    #[serde(default)]
    pub text_body: String,
    #[serde(default)]
    pub in_reply_to: String,
    #[serde(default)]
    pub references: String,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
    pub message_id: String,
    pub saved_to_sent: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionReport {
    pub ok: bool,
    pub imap_ok: bool,
    pub smtp_ok: bool,
    pub imap_message: String,
    pub smtp_message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    pub account_id: i64,
    pub imported: u32,
    pub updated: u32,
    pub removed: u32,
    #[serde(default)]
    pub skipped: u32,
    pub folders: u32,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActionOutcome {
    pub ok: bool,
    pub pending: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOptions {
    #[serde(default = "default_page")]
    pub page_size: usize,
    #[serde(default)]
    pub offset: u32,
    /// Only synchronize a single folder (used by "load more" and after a move).
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub force_full: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            page_size: DEFAULT_FETCH_PAGE,
            offset: 0,
            folder: None,
            force_full: false,
        }
    }
}

impl SyncOptions {
    pub fn clamped_page_size(&self) -> usize {
        self.page_size.clamp(1, MAX_FETCH_PAGE)
    }
}

/// A folder parsed from IMAP LIST, independent of the network implementation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFolder {
    pub name: String,
    pub display_name: String,
    pub delimiter: String,
    pub special_use: String,
    pub selectable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderStatus {
    pub uidvalidity: u32,
    pub exists: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFlags {
    pub uid: u32,
    pub flags: Vec<String>,
}

/// Complete RFC 822 source for a UID. Parsing happens in the sync layer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchedMessage {
    pub uid: u32,
    pub flags: Vec<String>,
    pub size: u32,
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ParsedAttachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub is_inline: bool,
    pub content_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMessage {
    pub message_id: String,
    pub in_reply_to: String,
    pub references: String,
    pub sender_name: String,
    pub sender_email: String,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub date_ts: i64,
    pub body_text: String,
    pub body_html: String,
    pub preview: String,
    pub attachments: Vec<ParsedAttachment>,
}

pub fn flags_include(flags: &[String], wanted: &str) -> bool {
    flags.iter().any(|f| f.eq_ignore_ascii_case(wanted))
}

pub fn flags_to_set(flags: &[String]) -> (bool, bool, bool) {
    (
        flags_include(flags, "\\Seen"),
        flags_include(flags, "\\Flagged"),
        flags_include(flags, "\\Answered"),
    )
}

/// Normalize a folder's SPECIAL-USE attribute and infer common well-known folders
/// from their names when the server does not advertise SPECIAL-USE.
pub fn infer_special_use(attributes: &[String], name: &str) -> String {
    for attr in attributes {
        let lower = attr.to_ascii_lowercase();
        for (needle, value) in [
            ("\\sent", "sent"),
            ("\\drafts", "drafts"),
            ("\\trash", "trash"),
            ("\\junk", "junk"),
            ("\\archive", "archive"),
            ("\\all", "all"),
            ("\\flagged", "flagged"),
        ] {
            if lower == needle {
                return value.to_string();
            }
        }
    }
    let leaf = name.rsplit(['/', '.']).next().unwrap_or(name).to_lowercase();
    match leaf.as_str() {
        "inbox" => "inbox",
        "sent" | "sent items" | "sent messages" | "отправленные" => "sent",
        "drafts" | "черновики" => "drafts",
        "trash" | "deleted items" | "deleted messages" | "корзина" => "trash",
        "junk" | "spam" | "спам" => "junk",
        "archive" | "архив" => "archive",
        "all mail" | "все письма" => "all",
        "starred" | "flagged" | "помеченные" => "flagged",
        _ => "",
    }
    .to_string()
}

pub fn friendly_folder_name(name: &str, special_use: &str) -> String {
    match special_use {
        "inbox" => "Входящие".into(),
        "sent" => "Отправленные".into(),
        "drafts" => "Черновики".into(),
        "trash" => "Корзина".into(),
        "junk" => "Спам".into(),
        "archive" => "Архив".into(),
        "all" => "Все письма".into(),
        "flagged" => "Важные".into(),
        _ => name.to_string(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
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

impl GeneralSettings {
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.poll_interval_minutes, 1 | 5 | 15 | 30) {
            self.poll_interval_minutes = 1;
        }
        if !self.tray_enabled {
            self.close_to_tray = false;
        }
        self
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub settings: GeneralSettings,
    pub supports_tray: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_use_prefers_attributes_then_names() {
        assert_eq!(infer_special_use(&["\\Sent".into()], "Отправленные"), "sent");
        assert_eq!(infer_special_use(&[], "INBOX"), "inbox");
        assert_eq!(infer_special_use(&[], "[Gmail]/All Mail"), "all");
        assert_eq!(infer_special_use(&[], "Корзина"), "trash");
        assert_eq!(infer_special_use(&[], "Projects"), "");
    }

    #[test]
    fn flag_sets_are_case_insensitive() {
        let (seen, flagged, answered) =
            flags_to_set(&["\\seen".into(), "\\FLAGGED".into(), "$Custom".into()]);
        assert!(seen && flagged && !answered);
    }

    #[test]
    fn page_size_is_bounded() {
        assert_eq!(SyncOptions { page_size: 0, ..Default::default() }.clamped_page_size(), 1);
        assert_eq!(SyncOptions { page_size: 5000, ..Default::default() }.clamped_page_size(), MAX_FETCH_PAGE);
    }

    #[test]
    fn general_settings_defaults_enable_background_features() {
        let settings = GeneralSettings::default();
        assert!(settings.notifications && settings.background_sync);
        assert!(settings.tray_enabled && settings.close_to_tray);
        assert_eq!(settings.poll_interval_minutes, 1);
        assert!(!settings.load_remote_images);
    }

    #[test]
    fn general_settings_roundtrip_and_normalize_invalid_values() {
        let old = serde_json::from_str::<GeneralSettings>(r#"{"notifications":false}"#).unwrap();
        assert!(
            !old.notifications
                && old.background_sync
                && old.tray_enabled
                && !old.load_remote_images
        );
        let unsafe_tray = GeneralSettings {
            tray_enabled: false,
            close_to_tray: true,
            poll_interval_minutes: 17,
            ..Default::default()
        }
        .sanitized();
        assert!(!unsafe_tray.close_to_tray);
        assert_eq!(unsafe_tray.poll_interval_minutes, 1);
        let json = serde_json::to_string(&unsafe_tray).unwrap();
        assert_eq!(serde_json::from_str::<GeneralSettings>(&json).unwrap(), unsafe_tray);
    }

    #[test]
    fn remote_image_loading_is_opt_in_and_persists() {
        assert!(!GeneralSettings::default().load_remote_images);
        let enabled = GeneralSettings {
            load_remote_images: true,
            ..Default::default()
        }
        .sanitized();
        assert!(enabled.load_remote_images);
        let json = serde_json::to_string(&enabled).unwrap();
        assert!(json.contains(r#""loadRemoteImages":true"#));
        assert_eq!(serde_json::from_str::<GeneralSettings>(&json).unwrap(), enabled);

        let old = serde_json::from_str::<GeneralSettings>(r#"{"notifications":false}"#).unwrap();
        assert!(!old.load_remote_images);
    }
}
