use std::time::Duration;

use lettre::message::header::{ContentDisposition, ContentTransferEncoding, ContentType};
use lettre::message::{Mailbox, Message, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{Address as LettreAddress, SmtpTransport};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::mime::{parse_addresses, safe_attachment_name};
use crate::models::{Account, Address, DraftAttachment, SendRequest};

pub const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_TOTAL_ATTACHMENT_BYTES: usize = 40 * 1024 * 1024;

/// Fully materialized attachment, independent from its draft source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedAttachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

fn extension_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt") | Some("md") | Some("csv") => "text/plain; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

fn push_attachment(
    db: &Db,
    item: &DraftAttachment,
    total: &mut usize,
    out: &mut Vec<PreparedAttachment>,
) -> AppResult<()> {
    let (name, content_type, data) = if let Some(id) = item.attachment_id {
        let (meta, data) = db.attachment_meta_and_data(id)?;
        (meta.name, meta.content_type, data)
    } else if let Some(path) = item.path.as_deref().filter(|p| !p.trim().is_empty()) {
        let safe = safe_attachment_name(&item.name, "attachment.bin");
        let content_type = extension_type(&safe).to_string();
        let data = std::fs::read(path).map_err(|error| {
            AppError::msg(format!(
                "Не удалось прочитать вложение «{safe}»: {error}. Выберите файл повторно."
            ))
        })?;
        (safe, content_type, data)
    } else {
        return Err(AppError::msg(format!(
            "Вложение «{}» не имеет источника файла. Удалите его и прикрепите заново.",
            item.name
        )));
    };
    let name = safe_attachment_name(&name, "attachment.bin");
    if data.len() > MAX_ATTACHMENT_BYTES {
        return Err(AppError::msg(format!(
            "Вложение «{name}» больше 25 МБ; такое вложение нельзя отправить."
        )));
    }
    *total = total.saturating_add(data.len());
    if *total > MAX_TOTAL_ATTACHMENT_BYTES {
        return Err(AppError::msg(
            "Суммарный размер вложений больше 40 МБ. Уменьшите их количество.",
        ));
    }
    let content_type = if ContentType::parse(&content_type).is_ok() {
        content_type
    } else {
        "application/octet-stream".to_string()
    };
    out.push(PreparedAttachment { name, content_type, data });
    Ok(())
}

pub fn collect_attachments(db: &Db, items: &[DraftAttachment]) -> AppResult<Vec<PreparedAttachment>> {
    let mut total = 0usize;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        push_attachment(db, item, &mut total, &mut out)?;
    }
    Ok(out)
}

fn to_mailbox(address: &Address) -> AppResult<Mailbox> {
    let email: LettreAddress = address
        .email
        .trim()
        .parse()
        .map_err(|_| AppError::msg(format!("Некорректный адрес: {}", address.email)))?;
    let name = address.name.trim();
    Ok(Mailbox::new(
        (!name.is_empty()).then(|| name.to_string()),
        email,
    ))
}

pub fn new_message_id(email: &str) -> String {
    let domain = email
        .rsplit_once('@')
        .map(|(_, domain)| {
            domain
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
                .collect::<String>()
        })
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "neun-mail.local".into());
    format!("<{}@{}>", uuid::Uuid::new_v4(), domain)
}

/// Build an RFC 5322 message. Exposed for unit tests; SMTP delivery is separate.
pub fn build_email(
    account: &Account,
    request: &SendRequest,
    attachments: &[PreparedAttachment],
) -> AppResult<(Message, String)> {
    let to = parse_addresses(&request.to)?;
    let cc = parse_addresses(&request.cc)?;
    let bcc = parse_addresses(&request.bcc)?;
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err(AppError::msg("Укажите хотя бы одного получателя."));
    }
    if request.subject.trim().is_empty() {
        return Err(AppError::msg("Укажите тему письма."));
    }
    let from = to_mailbox(&Address {
        name: account.name.clone(),
        email: account.email.clone(),
    })?;
    let message_id = new_message_id(&account.email);
    let mut builder = Message::builder()
        .from(from)
        .subject(request.subject.replace(['\r', '\n'], " "))
        .date_now()
        .message_id(Some(message_id.clone()));
    for address in &to {
        builder = builder.to(to_mailbox(address)?);
    }
    for address in &cc {
        builder = builder.cc(to_mailbox(address)?);
    }
    for address in &bcc {
        builder = builder.bcc(to_mailbox(address)?);
    }
    if !request.in_reply_to.trim().is_empty() {
        builder = builder.in_reply_to(request.in_reply_to.replace(['\r', '\n'], " ").trim().to_string());
    }
    if !request.references.trim().is_empty() {
        builder = builder.references(
            request
                .references
                .replace(['\r', '\n'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        );
    }

    let plain = SinglePart::plain(request.text_body.clone());
    let message = if attachments.is_empty() {
        builder
            .singlepart(plain)
            .map_err(|e| AppError::msg(format!("Не удалось собрать письмо: {e}")))?
    } else {
        let mut multipart = MultiPart::mixed().singlepart(plain);
        for attachment in attachments {
            let content_type = ContentType::parse(&attachment.content_type)
                .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
            // Force base64 for every attachment. Letting lettre choose
            // quoted-printable/7bit lets SMTP canonicalize text line endings,
            // changing the decoded attachment bytes. Base64 is byte-exact for
            // text and binary files alike.
            let part = SinglePart::builder()
                .header(ContentDisposition::attachment(&attachment.name))
                .header(content_type)
                .header(ContentTransferEncoding::Base64)
                .body(attachment.data.clone());
            multipart = multipart.singlepart(part);
        }
        builder
            .multipart(multipart)
            .map_err(|e| AppError::msg(format!("Не удалось собрать письмо: {e}")))?
    };
    Ok((message, message_id))
}

fn transport(account: &Account, password: &str) -> AppResult<SmtpTransport> {
    let builder = if account.smtp_security == "starttls" {
        SmtpTransport::starttls_relay(&account.smtp_host)
    } else {
        SmtpTransport::relay(&account.smtp_host)
    }
    .map_err(|e| AppError::network(format!("Некорректный адрес SMTP-сервера: {e}")))?;
    Ok(builder
        .port(account.smtp_port)
        .credentials(Credentials::new(
            account.username.clone(),
            password.to_string(),
        ))
        .timeout(Some(Duration::from_secs(30)))
        .build())
}

pub async fn test_smtp(account: &Account, password: &str) -> AppResult<()> {
    let transport = transport(account, password)?;
    let test = tokio::task::spawn_blocking(move || transport.test_connection())
        .await
        .map_err(|_| AppError::msg("Проверка SMTP была прервана."))?;
    match test {
        Ok(true) => Ok(()),
        Ok(false) => Err(AppError::network("SMTP-сервер не подтвердил соединение.")),
        Err(error) => Err(AppError::network(format!(
            "Не удалось проверить SMTP: {error}. Проверьте адрес, порт, тип шифрования и пароль приложения."
        ))),
    }
}

pub async fn send_email(account: &Account, password: &str, message: Message) -> AppResult<()> {
    let builder = if account.smtp_security == "starttls" {
        AsyncSmtpTransport::<lettre::Tokio1Executor>::starttls_relay(&account.smtp_host)
    } else {
        AsyncSmtpTransport::<lettre::Tokio1Executor>::relay(&account.smtp_host)
    }
    .map_err(|e| AppError::network(format!("Некорректный адрес SMTP-сервера: {e}")))?;
    let transport = builder
        .port(account.smtp_port)
        .credentials(Credentials::new(
            account.username.clone(),
            password.to_string(),
        ))
        .timeout(Some(Duration::from_secs(30)))
        .build();
    let response = lettre::AsyncTransport::send(&transport, message).await.map_err(|error| {
        // Never include the password or raw credentials in an error message.
        AppError::network(format!(
            "SMTP-сервер не принял письмо: {error}. Проверьте подключение и повторите отправку."
        ))
    })?;
    if !response.is_positive() {
        return Err(AppError::network(format!(
            "SMTP-сервер отклонил письмо: {}",
            response.message().collect::<Vec<_>>().join(" ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DraftAttachment;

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

    fn request() -> SendRequest {
        SendRequest {
            draft_id: None,
            account_id: 1,
            to: "Анна <anna@example.org>".into(),
            cc: "copy@example.org".into(),
            bcc: String::new(),
            subject: "Привет".into(),
            text_body: "Текст письма".into(),
            in_reply_to: "<old@example.org>".into(),
            references: "<old@example.org>".into(),
            attachments: vec![],
        }
    }

    #[test]
    fn builds_plain_message_with_reply_headers() {
        let (message, id) = build_email(&account(), &request(), &[]).unwrap();
        let raw = String::from_utf8(message.formatted()).unwrap();
        assert!(id.starts_with('<') && id.ends_with("@example.org>"));
        assert!(raw.contains("Subject:"));
        assert!(raw.to_ascii_lowercase().contains("in-reply-to:"));
        assert!(raw.to_ascii_lowercase().contains("references:"));
        assert!(raw.contains("me@example.org"));
        assert!(raw.contains("copy@example.org"));
    }

    #[test]
    fn attachment_uses_safe_filename_and_mime_type() {
        let attachments = vec![PreparedAttachment {
            name: "отчёт.txt".into(),
            content_type: "text/plain; charset=utf-8".into(),
            data: "данные".as_bytes().to_vec(),
        }];
        let (message, _) = build_email(&account(), &request(), &attachments).unwrap();
        let raw = String::from_utf8_lossy(&message.formatted()).to_string();
        let lower = raw.to_ascii_lowercase();
        assert!(lower.contains("multipart/mixed"));
        assert!(lower.contains("content-disposition: attachment"));
        assert!(lower.contains("text/plain"));
    }

    #[test]
    fn text_attachment_uses_base64_to_preserve_exact_bytes() {
        let original = b"line one\nline two\n".to_vec();
        let attachments = vec![PreparedAttachment {
            name: "note.txt".into(),
            content_type: "text/plain; charset=utf-8".into(),
            data: original.clone(),
        }];
        let (message, _) = build_email(&account(), &request(), &attachments).unwrap();
        let raw = message.formatted();
        let parsed = mailparse::parse_mail(&raw).unwrap();
        let part = parsed
            .subparts
            .iter()
            .find(|part| part.ctype.mimetype == "text/plain" && part.get_content_disposition().disposition == mailparse::DispositionType::Attachment)
            .expect("text attachment part");
        let encoding = part
            .headers
            .iter()
            .find(|header| header.get_key().eq_ignore_ascii_case("content-transfer-encoding"))
            .map(|header| header.get_value().to_ascii_lowercase());
        assert_eq!(encoding.as_deref(), Some("base64"));
        assert_eq!(part.get_body().unwrap().as_bytes(), original.as_slice());
    }

    #[test]
    fn missing_recipient_and_bad_addresses_are_rejected() {
        let mut req = request();
        req.to = "not an address".into();
        assert!(build_email(&account(), &req, &[]).is_err());
        let mut req = request();
        req.to = String::new();
        req.cc = String::new();
        assert!(build_email(&account(), &req, &[]).is_err());
    }

    #[test]
    fn prepared_attachment_limit_and_source_validation() {
        let db = Db::open_in_memory().unwrap();
        let item = DraftAttachment { name: "ghost.txt".into(), size: 1, path: Some("does-not-exist-xyz".into()), attachment_id: None };
        assert!(collect_attachments(&db, &[item]).is_err());
    }

    #[test]
    fn new_message_id_has_valid_domain() {
        let id = new_message_id("user@mail.example.org");
        assert!(id.starts_with('<'));
        assert!(id.ends_with("@mail.example.org>"));
    }
}
