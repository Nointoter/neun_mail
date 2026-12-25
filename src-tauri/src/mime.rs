use std::collections::HashMap;
use std::sync::OnceLock;

use base64::Engine;
use regex::Regex;

use crate::error::{AppError, AppResult};
use crate::models::{Address, ParsedAttachment, ParsedMessage};

fn img_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").expect("valid img regex"))
}

fn src_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).expect("valid src regex")
    })
}

fn tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<[^>]+>").expect("valid tag regex"))
}

/// Parse an address header. Groups are flattened into their members.
pub fn parse_addresses_header(value: &str) -> Vec<Address> {
    let Ok(list) = mailparse::addrparse(value) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list.iter() {
        match item {
            mailparse::MailAddr::Single(single) => out.push(Address {
                name: single.display_name.clone().unwrap_or_default(),
                email: single.addr.clone(),
            }),
            mailparse::MailAddr::Group(group) => {
                for single in &group.addrs {
                    out.push(Address {
                        name: single.display_name.clone().unwrap_or_default(),
                        email: single.addr.clone(),
                    });
                }
            }
        }
    }
    out
}

pub fn parse_addresses(input: &str) -> AppResult<Vec<Address>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let list = mailparse::addrparse(trimmed)
        .map_err(|_| AppError::msg("Проверьте адреса получателей: найдена некорректная запись."))?;
    let mut out = Vec::new();
    for item in list.iter() {
        match item {
            mailparse::MailAddr::Single(single) => out.push(Address {
                name: single.display_name.clone().unwrap_or_default(),
                email: single.addr.clone(),
            }),
            mailparse::MailAddr::Group(group) => {
                for single in &group.addrs {
                    out.push(Address {
                        name: single.display_name.clone().unwrap_or_default(),
                        email: single.addr.clone(),
                    });
                }
            }
        }
    }
    if out.iter().any(|a| !valid_email(&a.email)) {
        return Err(AppError::msg(
            "Проверьте адреса получателей: адрес должен иметь вид name@example.com.",
        ));
    }
    Ok(out)
}

fn valid_email(value: &str) -> bool {
    let value = value.trim();
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && domain.contains('.')
}

pub fn format_address(a: &Address) -> String {
    if a.name.trim().is_empty() {
        a.email.clone()
    } else {
        format!("{} <{}>", a.name.trim(), a.email.trim())
    }
}

pub fn format_addresses(list: &[Address]) -> String {
    list.iter().map(format_address).collect::<Vec<_>>().join(", ")
}

/// Remove path separators, control characters and traversal components from
/// an attachment filename. The result is safe to use as a single path component.
pub fn safe_attachment_name(input: &str, fallback: &str) -> String {
    let base = input.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    trimmed.chars().take(180).collect()
}

fn text_from_html(html: &str) -> String {
    let without_tags = tag_re().replace_all(html, " ");
    let decoded = without_tags
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn make_preview(text: &str, html: &str) -> String {
    let source = if text.trim().is_empty() {
        text_from_html(html)
    } else {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut preview: String = source.chars().take(220).collect();
    if source.chars().count() > 220 {
        preview.push('…');
    }
    preview
}

fn html_without_active_content(html: &str) -> String {
    // Ammonia removes scripts, event handlers, iframes, forms, styles and unsafe
    // URL schemes. Links get rel="noopener noreferrer nofollow" by default.
    ammonia::Builder::default().clean(html).to_string()
}

fn src_of_img(tag: &str) -> Option<String> {
    let cap = src_attr_re().captures(tag)?;
    Some(
        cap.get(1)
            .or_else(|| cap.get(2))
            .or_else(|| cap.get(3))?
            .as_str()
            .trim()
            .trim_end_matches('/')
            .to_string(),
    )
}

fn is_remote(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
}

fn data_url_is_image(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    lower.starts_with("data:image/") && !lower.contains("image/svg")
}

fn normalize_cid(value: &str) -> String {
    let value = value.trim().trim_start_matches("cid:").trim_matches(['<', '>']);
    urlencoding_decode(value).to_ascii_lowercase()
}

fn urlencoding_decode(value: &str) -> String {
    // Minimal percent-decoding for Content-ID values; invalid escapes are kept.
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Sanitize email HTML for display in a sandboxed iframe.
///
/// * `allow_remote == false`: HTTP(S) images are removed and counted.
/// * `allow_remote == true`: HTTPS images are kept; HTTP and protocol-relative
///   images are still blocked.
/// * Content-ID images are replaced with `data:` URLs from `cids` so that a
///   message can render its inline images without any network access.
pub fn sanitize_html(
    html: &str,
    allow_remote: bool,
    cids: &HashMap<String, (String, Vec<u8>)>,
) -> (String, u32) {
    let engine = base64::engine::general_purpose::STANDARD;
    let mut blocked = 0u32;
    let mut replacements: Vec<String> = Vec::new();
    // Ammonia removes data:/cid: URLs. Replace every image with a plain-text
    // token first, sanitize the rest, then restore only images we validated.
    let without_imgs = img_tag_re().replace_all(html, |caps: &regex::Captures<'_>| {
        let tag = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        let Some(src) = src_of_img(tag) else {
            return String::new();
        };
        let lower = src.to_ascii_lowercase();
        let safe_img = if lower.starts_with("cid:") {
            let key = normalize_cid(&src);
            if let Some((mime, data)) = cids.get(&key) {
                let mime = mime.to_ascii_lowercase();
                let clean_mime: String = mime
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '+' | '-' | '.'))
                    .collect();
                if clean_mime.starts_with("image/")
                    && !clean_mime.contains("svg")
                    && data.len() <= 8 * 1024 * 1024
                {
                    let encoded = engine.encode(data);
                    Some(format!(
                        r#"<img src="data:{};base64,{}" alt="Встроенное изображение">"#,
                        clean_mime, encoded
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        } else if data_url_is_image(&src) {
            if safe_data_url(&src) {
                Some(format!(
                    r#"<img src="{}" alt="Встроенное изображение">"#,
                    src.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
                ))
            } else {
                None
            }
        } else if is_remote(&src) {
            if allow_remote && lower.starts_with("https://") {
                Some(format!(
                    r#"<img src="{}" alt="Внешнее изображение">"#,
                    src.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
                ))
            } else {
                blocked += 1;
                None
            }
        } else {
            None
        };
        if let Some(image) = safe_img {
            let token = format!("NEUNMAILIMGTOKEN{}END", replacements.len());
            replacements.push(image);
            token
        } else {
            String::new()
        }
    });
    let cleaned = html_without_active_content(&without_imgs);
    let mut restored = cleaned;
    for (index, image) in replacements.iter().enumerate() {
        restored = restored.replace(&format!("NEUNMAILIMGTOKEN{index}END"), image);
    }
    // Links open in a new, sandboxed browsing context. The iframe itself has an
    // empty sandbox attribute, so no script can run even if sanitization misses.
    let with_targets = restored.replace("<a ", "<a target=\"_blank\" rel=\"noopener noreferrer nofollow\" ");
    (with_targets, blocked)
}

fn safe_data_url(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    if !lower.starts_with("data:image/") || lower.contains("svg") {
        return false;
    }
    let Some((header, payload)) = src.split_once(',') else {
        return false;
    };
    header.to_ascii_lowercase().ends_with(";base64")
        && !payload.is_empty()
        && payload.len() <= 8 * 1024 * 1024
        && payload
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\r' | b'\n'))
}

fn header_value(part: &mailparse::ParsedMail<'_>, name: &str) -> String {
    part.headers
        .iter()
        .find(|h| h.get_key().eq_ignore_ascii_case(name))
        .map(|h| h.get_value())
        .unwrap_or_default()
}

fn collect_parts(
    part: &mailparse::ParsedMail<'_>,
    text: &mut String,
    html: &mut String,
    attachments: &mut Vec<ParsedAttachment>,
) {
    if part.ctype.mimetype.starts_with("multipart/") {
        for child in &part.subparts {
            collect_parts(child, text, html, attachments);
        }
        return;
    }

    let disposition = part.get_content_disposition();
    let filename = disposition
        .params
        .get("filename")
        .or_else(|| part.ctype.params.get("name"))
        .cloned()
        .unwrap_or_default();
    let is_attachment = matches!(disposition.disposition, mailparse::DispositionType::Attachment)
        || !filename.trim().is_empty();
    let is_plain = part.ctype.mimetype == "text/plain";
    let is_html = part.ctype.mimetype == "text/html";

    if (is_plain || is_html) && !is_attachment {
        match part.get_body() {
            Ok(body) => {
                if is_plain {
                    if !text.is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(body.trim_end_matches(['\r', '\n']));
                } else {
                    if !html.is_empty() {
                        html.push_str("\n<!-- alternative -->\n");
                    }
                    html.push_str(&body);
                }
            }
            Err(_) => {
                if let Ok(raw) = part.get_body_raw() {
                    let body = String::from_utf8_lossy(&raw).into_owned();
                    if is_plain {
                        text.push_str(&body);
                    } else {
                        html.push_str(&body);
                    }
                }
            }
        }
        return;
    }

    if let Ok(data) = part.get_body_raw() {
        let content_id = header_value(part, "Content-ID").trim_matches(['<', '>']).to_string();
        let is_inline =
            matches!(disposition.disposition, mailparse::DispositionType::Inline) && !content_id.is_empty();
        let name = if filename.trim().is_empty() {
            if content_id.is_empty() {
                format!("attachment-{}.bin", attachments.len() + 1)
            } else {
                format!("inline-{}.{}", attachments.len() + 1, extension_for(&part.ctype.mimetype))
            }
        } else {
            filename
        };
        attachments.push(ParsedAttachment {
            name: safe_attachment_name(&name, &format!("attachment-{}.bin", attachments.len() + 1)),
            content_type: part.ctype.mimetype.clone(),
            data,
            is_inline,
            content_id,
        });
    }
}

fn extension_for(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    }
}

/// Parse RFC 822 bytes into the data kept by the local cache. Malformed MIME is
/// tolerated where possible; only a message with no parseable headers fails.
pub fn parse_message(raw: &[u8]) -> AppResult<ParsedMessage> {
    let parsed = mailparse::parse_mail(raw)
        .map_err(|e| AppError::msg(format!("Не удалось разобрать письмо: {e}")))?;
    let from = parse_addresses_header(&header_value(&parsed, "From"));
    let first_from = from.first().cloned().unwrap_or_default();
    let date_header = header_value(&parsed, "Date");
    let date_ts = mailparse::dateparse(&date_header).unwrap_or(0);
    let mut body_text = String::new();
    let mut body_html = String::new();
    let mut attachments = Vec::new();
    collect_parts(&parsed, &mut body_text, &mut body_html, &mut attachments);
    let preview = make_preview(&body_text, &body_html);
    let email = first_from.email;
    Ok(ParsedMessage {
        message_id: header_value(&parsed, "Message-ID").trim().to_string(),
        in_reply_to: header_value(&parsed, "In-Reply-To").trim().to_string(),
        references: header_value(&parsed, "References").trim().to_string(),
        sender_name: first_from.name,
        sender_email: email,
        to: parse_addresses_header(&header_value(&parsed, "To")),
        cc: parse_addresses_header(&header_value(&parsed, "Cc")),
        bcc: parse_addresses_header(&header_value(&parsed, "Bcc")),
        subject: header_value(&parsed, "Subject"),
        date_ts,
        body_text,
        body_html,
        preview,
        attachments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mail() -> Vec<u8> {
        [
            "From: =?UTF-8?B?0JDQvdC90LA=?= <anna@example.org>",
            "To: Борис <boris@example.org>, carol@example.org",
            "Cc: dave@example.org",
            "Subject: =?UTF-8?B?0J/RgNC+0LLQtdGA0LrQsCDQv9C+0YfRgtGL?=",
            "Date: Fri, 25 Dec 2026 10:00:00 +0500",
            "Message-ID: <msg-1@example.org>",
            "In-Reply-To: <msg-0@example.org>",
            "References: <msg-0@example.org>",
            "MIME-Version: 1.0",
            "Content-Type: multipart/mixed; boundary=\"outer\"",
            "",
            "--outer",
            "Content-Type: multipart/alternative; boundary=\"alt\"",
            "",
            "--alt",
            "Content-Type: text/plain; charset=utf-8",
            "",
            "Привет, Борис! Это текстовая версия.",
            "--alt",
            "Content-Type: text/html; charset=utf-8",
            "",
            "<p>Привет, <b>Борис</b>!</p><script>alert(1)</script>",
            "--alt--",
            "--outer",
            "Content-Type: application/octet-stream; name=\"report.txt\"",
            "Content-Disposition: attachment; filename=\"report.txt\"",
            "Content-Transfer-Encoding: base64",
            "",
            "SGVsbG8gZnJvbSBhdHRhY2htZW50IQ==",
            "--outer--",
        ]
        .join("\r\n")
        .into_bytes()
    }

    #[test]
    fn parses_encoded_headers_bodies_and_attachments() {
        let msg = parse_message(&sample_mail()).unwrap();
        assert_eq!(msg.sender_name, "Анна");
        assert_eq!(msg.sender_email, "anna@example.org");
        assert_eq!(msg.subject, "Проверка почты");
        assert_eq!(msg.to.len(), 2);
        assert_eq!(msg.cc[0].email, "dave@example.org");
        assert!(msg.body_text.contains("текстовая версия"));
        assert!(msg.body_html.contains("<b>Борис</b>"));
        assert_eq!(msg.attachments.len(), 1);
        assert_eq!(msg.attachments[0].name, "report.txt");
        assert_eq!(msg.attachments[0].data, b"Hello from attachment!");
        assert!(msg.date_ts > 1_700_000_000);
    }

    #[test]
    fn sanitizer_removes_scripts_events_and_remote_images_by_default() {
        let html = r#"<html><body onload="evil()"><script>alert(1)</script>
            <p style="background:url(https://track.example/pixel)">Safe <a href="javascript:alert(2)">bad</a>
            <a href="https://example.org">good</a></p>
            <img src="https://tracker.example/open.gif" alt="x">
            <img src="data:image/png;base64,AAAA" alt="inline"></body></html>"#;
        let (clean, blocked) = sanitize_html(html, false, &HashMap::new());
        assert_eq!(blocked, 1);
        assert!(!clean.to_ascii_lowercase().contains("<script"));
        assert!(!clean.to_ascii_lowercase().contains("onload"));
        assert!(!clean.contains("javascript:"));
        assert!(!clean.contains("tracker.example"));
        assert!(clean.contains("https://example.org"));
        assert!(clean.contains("data:image/png;base64,AAAA"));
    }

    #[test]
    fn remote_images_require_opt_in_and_only_https() {
        let html = r#"<img src="https://cdn.example/a.png"><img src="http://cdn.example/b.png"><img src="//cdn.example/c.png">"#;
        let (clean, blocked) = sanitize_html(html, true, &HashMap::new());
        assert_eq!(blocked, 2);
        assert!(clean.contains("https://cdn.example/a.png"));
        assert!(!clean.contains("http://cdn.example"));
        assert!(!clean.contains("//cdn.example/c.png"));
    }

    #[test]
    fn cid_images_are_inlined_without_network() {
        let mut cids = HashMap::new();
        cids.insert("logo@example".into(), ("image/png".into(), vec![1, 2, 3]));
        let (clean, blocked) =
            sanitize_html(r#"<img src="cid:logo%40example" alt="logo">"#, false, &cids);
        assert_eq!(blocked, 0);
        assert!(clean.contains("data:image/png;base64,AQID"));
        assert!(!clean.contains("cid:"));
    }

    #[test]
    fn filenames_and_addresses_are_validated() {
        assert_eq!(safe_attachment_name("../../secret/письмо.pdf", "file.bin"), "письмо.pdf");
        assert_eq!(safe_attachment_name("..\\..\\x", "file.bin"), "x");
        assert_eq!(safe_attachment_name("...", "file.bin"), "file.bin");
        let addrs = parse_addresses("Анна <anna@example.org>, bob@example.net").unwrap();
        assert_eq!(addrs.len(), 2);
        assert_eq!(addrs[0].name, "Анна");
        assert!(parse_addresses("not-an-email").is_err());
    }

    #[test]
    fn html_only_message_gets_plain_preview() {
        let raw = b"From: a@example.org\r\nTo: b@example.org\r\nSubject: HTML\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello <b>world</b></p>";
        let msg = parse_message(raw).unwrap();
        assert_eq!(msg.preview, "Hello world");
        assert!(msg.body_text.is_empty());
        assert!(msg.body_html.contains("<b>world</b>"));
    }
}
