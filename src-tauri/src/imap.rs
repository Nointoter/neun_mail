use std::sync::Arc;
use std::time::Duration;

use async_imap::types::{Fetch, NameAttribute};
use async_imap::Session;
use async_trait::async_trait;
use futures_util::StreamExt;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use utf7_imap::{decode_utf7_imap, encode_utf7_imap};

use crate::error::{AppError, AppResult};
use crate::models::{
    friendly_folder_name, infer_special_use, Account, FetchedMessage, FolderStatus, RemoteFlags,
    RemoteFolder,
};
use crate::sync::MailSource;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

fn tls_connector() -> AppResult<TlsConnector> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

fn map_error(context: &str, error: impl std::fmt::Display) -> AppError {
    AppError::network(format!("{context}: {error}"))
}

async fn tcp_connect(host: &str, port: u16) -> AppResult<TcpStream> {
    let addr = format!("{host}:{port}");
    match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr)).await {
        Ok(Ok(stream)) => {
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
        Ok(Err(e)) => Err(map_error(
            "Не удалось открыть TCP-соединение с IMAP-сервером",
            e,
        )),
        Err(_) => Err(AppError::network(
            "IMAP-сервер не ответил за 25 секунд. Проверьте сеть, адрес и порт.",
        )),
    }
}

async fn connect_session(account: &Account, password: &str) -> AppResult<Session<TlsStream<TcpStream>>> {
    let connector = tls_connector()?;
    let server_name = ServerName::try_from(account.imap_host.clone())
        .map_err(|_| AppError::msg("Некорректное имя IMAP-сервера."))?;
    let tcp = tcp_connect(&account.imap_host, account.imap_port).await?;

    let tls = if account.imap_security == "starttls" {
        let mut client = async_imap::Client::new(tcp);
        // Read the plaintext greeting, request STARTTLS, then wrap the SAME TCP
        // stream in rustls. Certificate and hostname checks are always enabled.
        let _greeting = tokio::time::timeout(CONNECT_TIMEOUT, client.read_response())
            .await
            .map_err(|_| AppError::network("IMAP-сервер не прислал приветствие."))?
            .ok_or_else(|| AppError::network("IMAP-сервер закрыл соединение до STARTTLS."))?
            .map_err(|e| map_error("Ошибка приветствия IMAP", e))?;
        tokio::time::timeout(
            CONNECT_TIMEOUT,
            client.run_command_and_check_ok("STARTTLS", None),
        )
        .await
        .map_err(|_| AppError::network("IMAP-сервер не ответил на STARTTLS."))?
        .map_err(|e| {
            map_error(
                "IMAP-сервер отклонил STARTTLS; незашифрованное соединение не используется",
                e,
            )
        })?;
        let tcp = client.into_inner();
        tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| AppError::network("TLS-рукопожатие IMAP не завершилось вовремя."))?
            .map_err(|e| map_error("Не удалось установить защищённое IMAP-соединение", e))?
    } else {
        let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| AppError::network("TLS-рукопожатие IMAP не завершилось вовремя."))?
            .map_err(|e| map_error("Не удалось установить защищённое IMAP-соединение", e))?;
        let mut client = async_imap::Client::new(tls);
        let _greeting = tokio::time::timeout(CONNECT_TIMEOUT, client.read_response())
            .await
            .map_err(|_| AppError::network("IMAP-сервер не прислал приветствие."))?
            .ok_or_else(|| AppError::network("IMAP-сервер закрыл соединение."))?
            .map_err(|e| map_error("Ошибка приветствия IMAP", e))?;
        client.into_inner()
    };

    let client = async_imap::Client::new(tls);
    let session = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client.login(&account.username, password),
    )
    .await
    .map_err(|_| AppError::network("IMAP-сервер не ответил на вход."))?
    .map_err(|(e, _)| map_error("IMAP-сервер отклонил вход. Проверьте логин и пароль приложения", e))?;
    Ok(session)
}

pub struct ImapClient {
    session: Session<TlsStream<TcpStream>>,
}

impl ImapClient {
    pub async fn connect(account: &Account, password: &str) -> AppResult<Self> {
        Ok(Self {
            session: connect_session(account, password).await?,
        })
    }

    /// Validate credentials and INBOX access. Called by "Проверить соединение".
    pub async fn test(&mut self) -> AppResult<()> {
        self.session
            .select("INBOX")
            .await
            .map_err(|e| map_error("Не удалось открыть папку INBOX", e))?;
        self.session
            .noop()
            .await
            .map_err(|e| map_error("IMAP-сервер не прошёл проверку NOOP", e))?;
        Ok(())
    }

    pub async fn logout(mut self) {
        let _ = self.session.logout().await;
    }

    fn escape_set(uids: &[u32]) -> String {
        uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
    }

    fn collect_flags<'a>(fetch: &'a Fetch) -> Vec<String> {
        fetch
            .flags()
            .map(|flag| match flag {
                async_imap::types::Flag::Seen => "\\Seen".to_string(),
                async_imap::types::Flag::Answered => "\\Answered".to_string(),
                async_imap::types::Flag::Flagged => "\\Flagged".to_string(),
                async_imap::types::Flag::Deleted => "\\Deleted".to_string(),
                async_imap::types::Flag::Draft => "\\Draft".to_string(),
                async_imap::types::Flag::Recent => "\\Recent".to_string(),
                async_imap::types::Flag::MayCreate => "\\*".to_string(),
                async_imap::types::Flag::Custom(value) => value.to_string(),
            })
            .collect()
    }

    async fn store_flag(&mut self, uid: u32, flag: &str, enabled: bool) -> AppResult<()> {
        let query = format!(
            "{}FLAGS.SILENT ({})",
            if enabled { "+" } else { "-" },
            flag
        );
        let mut stream = self
            .session
            .uid_store(uid.to_string(), query)
            .await
            .map_err(|e| map_error("IMAP-сервер не принял изменение флага", e))?;
        while let Some(next) = stream.next().await {
            next.map_err(|e| map_error("IMAP-сервер вернул ошибку при изменении флага", e))?;
        }
        Ok(())
    }

    pub async fn set_flag(&mut self, uid: u32, flag: &str, enabled: bool) -> AppResult<()> {
        self.store_flag(uid, flag, enabled).await
    }

    pub async fn set_read(&mut self, uid: u32, read: bool) -> AppResult<()> {
        self.store_flag(uid, "\\Seen", read).await
    }

    pub async fn set_starred(&mut self, uid: u32, starred: bool) -> AppResult<()> {
        self.store_flag(uid, "\\Flagged", starred).await
    }

    pub async fn move_message(&mut self, uid: u32, target_folder: &str) -> AppResult<()> {
        // Folder names are stored exactly as returned by LIST. If MOVE is not
        // supported, fall back to COPY + mark deleted + expunge.
        match self.session.uid_mv(uid.to_string(), target_folder).await {
            Ok(()) => Ok(()),
            Err(move_error) => {
                self.session
                    .uid_copy(uid.to_string(), target_folder)
                    .await
                    .map_err(|copy_error| {
                        map_error(
                            &format!("Не удалось переместить письмо (MOVE: {move_error})"),
                            copy_error,
                        )
                    })?;
                self.store_flag(uid, "\\Deleted", true).await?;
                let expunged = self
                    .session
                    .uid_expunge(uid.to_string())
                    .await
                    .map_err(|e| map_error("Письмо скопировано, но не удалено из исходной папки", e))?;
                futures_util::pin_mut!(expunged);
                while let Some(next) = expunged.next().await {
                    next.map_err(|e| map_error("Ошибка EXPUNGE после перемещения", e))?;
                }
                Ok(())
            }
        }
    }

    pub async fn delete_message(&mut self, uid: u32) -> AppResult<()> {
        self.store_flag(uid, "\\Deleted", true).await?;
        let expunged = self
            .session
            .uid_expunge(uid.to_string())
            .await
            .map_err(|e| map_error("Не удалось окончательно удалить письмо", e))?;
        futures_util::pin_mut!(expunged);
        while let Some(next) = expunged.next().await {
            next.map_err(|e| map_error("Ошибка EXPUNGE при удалении", e))?;
        }
        Ok(())
    }

    pub async fn append_sent(&mut self, folder: &str, raw: &[u8]) -> AppResult<()> {
        self.session
            .append(folder, Some("(\\Seen)"), None, raw)
            .await
            .map_err(|e| map_error("Письмо отправлено, но копию не удалось сохранить в «Отправленные»", e))
    }
}

#[async_trait]
impl MailSource for ImapClient {
    async fn list_folders(&mut self) -> AppResult<Vec<RemoteFolder>> {
        let mut stream = self
            .session
            .list(None, Some("*"))
            .await
            .map_err(|e| map_error("Не удалось получить список папок IMAP", e))?;
        let mut folders = Vec::new();
        while let Some(next) = stream.next().await {
            let name = next.map_err(|e| map_error("Ошибка чтения списка папок IMAP", e))?;
            let raw_name = name.name().to_string();
            if raw_name.is_empty() {
                continue;
            }
            let attributes: Vec<String> = name
                .attributes()
                .iter()
                .map(|attr| match attr {
                    NameAttribute::NoSelect => "\\NoSelect".to_string(),
                    NameAttribute::NoInferiors => "\\NoInferiors".to_string(),
                    NameAttribute::Marked => "\\Marked".to_string(),
                    NameAttribute::Unmarked => "\\Unmarked".to_string(),
                    NameAttribute::All => "\\All".to_string(),
                    NameAttribute::Archive => "\\Archive".to_string(),
                    NameAttribute::Drafts => "\\Drafts".to_string(),
                    NameAttribute::Flagged => "\\Flagged".to_string(),
                    NameAttribute::Junk => "\\Junk".to_string(),
                    NameAttribute::Sent => "\\Sent".to_string(),
                    NameAttribute::Trash => "\\Trash".to_string(),
                    other => format!("{other:?}"),
                })
                .collect();
            let special_use = infer_special_use(&attributes, &raw_name);
            let selectable = !attributes
                .iter()
                .any(|a| a.eq_ignore_ascii_case("\\NoSelect"));
            let decoded = decode_utf7_imap(raw_name.clone());
            let display_name = friendly_folder_name(&decoded, &special_use);
            folders.push(RemoteFolder {
                name: raw_name,
                display_name,
                delimiter: name.delimiter().unwrap_or("/").to_string(),
                special_use,
                selectable,
            });
        }
        Ok(folders)
    }

    async fn select_folder(&mut self, folder: &str) -> AppResult<FolderStatus> {
        // `folder` is the raw name returned by LIST; IMAP modifies names in
        // modified UTF-7, so it must not be re-encoded here.
        let mailbox = self
            .session
            .select(folder)
            .await
            .map_err(|e| map_error("Не удалось открыть папку IMAP", e))?;
        Ok(FolderStatus {
            uidvalidity: mailbox.uid_validity.unwrap_or(0),
            exists: mailbox.exists,
        })
    }

    async fn search_all(&mut self) -> AppResult<Vec<u32>> {
        let mut uids: Vec<u32> = self
            .session
            .uid_search("ALL")
            .await
            .map_err(|e| map_error("Не удалось получить список писем IMAP", e))?
            .into_iter()
            .collect();
        uids.sort_unstable();
        Ok(uids)
    }

    async fn fetch_messages(&mut self, uids: &[u32]) -> AppResult<Vec<FetchedMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = Self::escape_set(uids);
        let mut stream = self
            .session
            .uid_fetch(&set, "(UID FLAGS RFC822.SIZE BODY.PEEK[])")
            .await
            .map_err(|e| map_error("Не удалось загрузить письма из IMAP", e))?;
        let mut out = Vec::with_capacity(uids.len());
        while let Some(next) = stream.next().await {
            let fetch = next.map_err(|e| map_error("Ошибка чтения письма из IMAP", e))?;
            let Some(uid) = fetch.uid else { continue };
            let raw = fetch.body().unwrap_or_default().to_vec();
            if raw.is_empty() {
                continue;
            }
            out.push(FetchedMessage {
                uid,
                flags: Self::collect_flags(&fetch),
                size: fetch.size.unwrap_or(raw.len() as u32),
                raw,
            });
        }
        Ok(out)
    }

    async fn fetch_flags(&mut self, uids: &[u32]) -> AppResult<Vec<RemoteFlags>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = Self::escape_set(uids);
        let mut stream = self
            .session
            .uid_fetch(&set, "(UID FLAGS)")
            .await
            .map_err(|e| map_error("Не удалось обновить флаги писем", e))?;
        let mut out = Vec::with_capacity(uids.len());
        while let Some(next) = stream.next().await {
            let fetch = next.map_err(|e| map_error("Ошибка чтения флагов писем", e))?;
            if let Some(uid) = fetch.uid {
                out.push(RemoteFlags {
                    uid,
                    flags: Self::collect_flags(&fetch),
                });
            }
        }
        Ok(out)
    }
}

/// Kept public for folder names in tests and UI helpers.
pub fn encode_folder_name(name: &str) -> String {
    encode_utf7_imap(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf7_folder_names_round_trip() {
        let raw = encode_folder_name("Отправленные");
        assert_eq!(decode_utf7_imap(raw), "Отправленные");
    }
}
