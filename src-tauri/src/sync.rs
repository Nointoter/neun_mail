use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::mime::parse_message;
use crate::models::{
    flags_to_set, FetchedMessage, FolderStatus, RemoteFlags, RemoteFolder, SyncOptions, SyncOutcome,
};

/// Network-facing IMAP operations required by the synchronization engine.
/// Keeping this as a trait lets the orchestration be tested without a live
/// mailbox; the production implementation lives in `imap.rs`.
#[async_trait]
pub trait MailSource: Send {
    async fn list_folders(&mut self) -> AppResult<Vec<RemoteFolder>>;
    async fn select_folder(&mut self, folder: &str) -> AppResult<FolderStatus>;
    async fn search_all(&mut self) -> AppResult<Vec<u32>>;
    async fn fetch_messages(&mut self, uids: &[u32]) -> AppResult<Vec<FetchedMessage>>;
    async fn fetch_flags(&mut self, uids: &[u32]) -> AppResult<Vec<RemoteFlags>>;
}

const FETCH_BATCH: usize = 25;
const FLAG_BATCH: usize = 150;

pub async fn sync_account(
    source: &mut dyn MailSource,
    db: &Db,
    account_id: i64,
    options: &SyncOptions,
) -> AppResult<SyncOutcome> {
    let now = chrono::Utc::now().timestamp();
    let remote_folders = source.list_folders().await?;
    db.replace_folders(account_id, &remote_folders)?;

    let targets: Vec<RemoteFolder> = if let Some(name) = &options.folder {
        remote_folders
            .iter()
            .filter(|f| f.name == *name && f.selectable)
            .cloned()
            .collect::<Vec<_>>()
    } else {
        remote_folders
            .iter()
            .filter(|f| f.selectable && f.special_use != "all" && f.special_use != "flagged")
            .cloned()
            .collect()
    };
    if targets.is_empty() {
        return Err(AppError::msg(
            "Не найдено ни одной доступной папки для синхронизации.",
        ));
    }

    let page_size = options.clamped_page_size();
    let offset = options.offset as usize;
    let mut outcome = SyncOutcome {
        account_id,
        folders: targets.len() as u32,
        ..Default::default()
    };

    for folder in targets {
        let status = source.select_folder(&folder.name).await?;
        db.prepare_folder_sync(account_id, &folder.name, &status)?;

        let mut all_uids = source.search_all().await?;
        // UID SEARCH returns a set; newest-first pagination is deterministic.
        all_uids.sort_unstable_by(|a, b| b.cmp(a));
        all_uids.dedup();
        let remote_set: HashSet<u32> = all_uids.iter().copied().collect();
        let existing = db.cached_uids(account_id, &folder.name, status.uidvalidity)?;

        let page: Vec<u32> = all_uids
            .iter()
            .skip(offset)
            .take(page_size)
            .copied()
            .collect();
        let to_fetch: Vec<u32> = page
            .into_iter()
            .filter(|uid| options.force_full || !existing.contains(uid))
            .collect();

        for chunk in to_fetch.chunks(FETCH_BATCH) {
            let fetched = source.fetch_messages(chunk).await?;
            for item in fetched {
                match parse_message(&item.raw) {
                    Ok(parsed) => {
                        let was_cached = existing.contains(&item.uid);
                        db.store_parsed_message(
                            account_id,
                            &folder.name,
                            item.uid,
                            status.uidvalidity,
                            &item.flags,
                            &parsed,
                            now,
                        )?;
                        if was_cached {
                            outcome.updated += 1;
                        } else {
                            outcome.imported += 1;
                        }
                    }
                    Err(_) => outcome.skipped += 1,
                }
            }
        }

        // Flags can change on the server without a new UID. Query them for all
        // cached messages that still exist, including pages outside this batch.
        let cached_after = db.cached_uids(account_id, &folder.name, status.uidvalidity)?;
        let mut flag_uids: Vec<u32> = cached_after
            .iter()
            .filter(|uid| remote_set.contains(uid))
            .copied()
            .collect();
        flag_uids.sort_unstable();
        for chunk in flag_uids.chunks(FLAG_BATCH) {
            let flags = source.fetch_flags(chunk).await?;
            db.apply_remote_flags(account_id, &folder.name, status.uidvalidity, &flags)?;
        }

        // A UID absent from SEARCH ALL was deleted or moved on another client.
        // Its local copy should disappear rather than remain as a ghost.
        outcome.removed += db.remove_messages_not_remote(
            account_id,
            &folder.name,
            status.uidvalidity,
            &remote_set,
        )?;
        db.mark_folder_synced(
            account_id,
            &folder.name,
            status.uidvalidity,
            status.exists,
            now,
        )?;
    }

    outcome.message = if outcome.imported == 0 && outcome.updated == 0 && outcome.removed == 0 {
        "Синхронизация завершена: новых изменений нет.".into()
    } else {
        format!(
            "Загружено {}, обновлено {}, удалено {}.",
            outcome.imported, outcome.updated, outcome.removed
        )
    };
    Ok(outcome)
}

/// Retry only the supplied operation. Sleeps between attempts; tested with
/// zero-delay schedules. All errors are retryable at this layer, callers decide
/// which operations to wrap.
pub async fn retry_async<T, F, Fut>(
    mut operation: F,
    delays_ms: &[u64],
) -> AppResult<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = AppResult<T>>,
{
    let mut last_error = None;
    for (attempt, delay) in std::iter::once(&0u64).chain(delays_ms.iter()).enumerate() {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(*delay)).await;
        }
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| AppError::msg("Операция не выполнена.")))
}

pub fn flags_for_update(flags: &[String], read: Option<bool>, star: Option<bool>) -> (Vec<String>, Vec<String>) {
    let (mut seen, mut flagged, _) = flags_to_set(flags);
    if let Some(value) = read {
        seen = value;
    }
    if let Some(value) = star {
        flagged = value;
    }
    let mut add = Vec::new();
    let mut remove = Vec::new();
    for (enabled, name) in [(seen, "\\Seen"), (flagged, "\\Flagged")] {
        if enabled {
            add.push(name.to_string());
        } else {
            remove.push(name.to_string());
        }
    }
    (add, remove)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{infer_special_use, RemoteFolder};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockState {
        folders: Vec<RemoteFolder>,
        statuses: HashMap<String, FolderStatus>,
        uids: HashMap<String, Vec<u32>>,
        messages: HashMap<(String, u32), FetchedMessage>,
        flags: HashMap<(String, u32), Vec<String>>,
        fetch_calls: Vec<Vec<u32>>,
    }

    #[derive(Clone)]
    struct MockSource {
        state: Arc<Mutex<MockState>>,
        current: String,
    }

    #[async_trait]
    impl MailSource for MockSource {
        async fn list_folders(&mut self) -> AppResult<Vec<RemoteFolder>> {
            Ok(self.state.lock().unwrap().folders.clone())
        }

        async fn select_folder(&mut self, folder: &str) -> AppResult<FolderStatus> {
            self.current = folder.to_string();
            Ok(self
                .state
                .lock()
                .unwrap()
                .statuses
                .get(folder)
                .cloned()
                .ok_or_else(|| AppError::msg("no such mock folder"))?)
        }

        async fn search_all(&mut self) -> AppResult<Vec<u32>> {
            Ok(self
                .state
                .lock()
                .unwrap()
                .uids
                .get(&self.current)
                .cloned()
                .unwrap_or_default())
        }

        async fn fetch_messages(&mut self, uids: &[u32]) -> AppResult<Vec<FetchedMessage>> {
            let mut state = self.state.lock().unwrap();
            state.fetch_calls.push(uids.to_vec());
            Ok(uids
                .iter()
                .filter_map(|uid| state.messages.get(&(self.current.clone(), *uid)).cloned())
                .collect())
        }

        async fn fetch_flags(&mut self, uids: &[u32]) -> AppResult<Vec<RemoteFlags>> {
            let state = self.state.lock().unwrap();
            Ok(uids
                .iter()
                .map(|uid| RemoteFlags {
                    uid: *uid,
                    flags: state
                        .flags
                        .get(&(self.current.clone(), *uid))
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect())
        }
    }

    fn raw_mail(subject: &str) -> Vec<u8> {
        format!(
            "From: Анна <anna@example.org>\r\nTo: me@example.org\r\nSubject: {subject}\r\nDate: Fri, 25 Dec 2026 10:00:00 +0500\r\nMessage-ID: <{subject}@example.org>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nТело письма {subject}"
        )
        .into_bytes()
    }

    fn setup_db() -> (Db, i64) {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .insert_account("Тест", "me@example.org", "imap.example.org", 993, "tls", "smtp.example.org", 465, "tls", "me@example.org", 1)
            .unwrap();
        (db, id)
    }

    fn mock(name: &str, special: &str, uidvalidity: u32, count: u32) -> (MockSource, Arc<Mutex<MockState>>) {
        let mut state = MockState::default();
        let folder = RemoteFolder {
            name: name.into(),
            display_name: name.into(),
            delimiter: "/".into(),
            special_use: infer_special_use(&[], special),
            selectable: true,
        };
        state.folders.push(folder);
        state.statuses.insert(name.into(), FolderStatus { uidvalidity, exists: count });
        state.uids.insert(name.into(), (1..=count).collect());
        for uid in 1..=count {
            state.messages.insert(
                (name.into(), uid),
                FetchedMessage {
                    uid,
                    flags: vec!["\\Seen".into()],
                    size: 100,
                    raw: raw_mail(&format!("msg-{uid}")),
                },
            );
        }
        let state = Arc::new(Mutex::new(state));
        (MockSource { state: state.clone(), current: String::new() }, state)
    }

    #[tokio::test]
    async fn incremental_sync_paginates_and_persists_messages() {
        let (db, id) = setup_db();
        let (mut source, state) = mock("INBOX", "inbox", 7, 5);
        let first = sync_account(&mut source, &db, id, &SyncOptions { page_size: 2, ..Default::default() }).await.unwrap();
        assert_eq!(first.imported, 2);
        assert_eq!(first.folders, 1);
        let cached = db.cached_uids(id, "INBOX", 7).unwrap();
        assert!(cached.contains(&5) && cached.contains(&4));
        assert_eq!(cached.len(), 2);
        assert_eq!(state.lock().unwrap().fetch_calls[0], vec![5, 4]);

        let more = sync_account(&mut source, &db, id, &SyncOptions { page_size: 2, offset: 2, folder: Some("INBOX".into()), ..Default::default() }).await.unwrap();
        assert_eq!(more.imported, 2);
        assert_eq!(db.cached_uids(id, "INBOX", 7).unwrap().len(), 4);

        // A remote flag change is reflected by the next incremental sync.
        state.lock().unwrap().flags.insert(("INBOX".into(), 5), vec!["\\Seen".into()]);
        // The mock's message flags are used for newly fetched messages, while
        // existing messages come from fetch_flags after a flag change.
        state.lock().unwrap().flags.insert(("INBOX".into(), 4), vec!["\\Seen".into(), "\\Flagged".into()]);
        sync_account(&mut source, &db, id, &SyncOptions { page_size: 2, ..Default::default() }).await.unwrap();
        let (list, _) = db.list_messages(id, "INBOX", 0, 20, None).unwrap();
        let four = list.iter().find(|m| m.uid == 4).unwrap();
        assert!(four.is_starred);
    }

    #[tokio::test]
    async fn deletion_and_uidvalidity_reset_keep_cache_consistent() {
        let (db, id) = setup_db();
        let (mut source, state) = mock("INBOX", "inbox", 1, 3);
        sync_account(&mut source, &db, id, &SyncOptions { page_size: 20, ..Default::default() }).await.unwrap();
        assert_eq!(db.cached_uids(id, "INBOX", 1).unwrap().len(), 3);

        state.lock().unwrap().uids.insert("INBOX".into(), vec![1, 3]);
        let outcome = sync_account(&mut source, &db, id, &SyncOptions { page_size: 20, ..Default::default() }).await.unwrap();
        assert_eq!(outcome.removed, 1);
        let cached = db.cached_uids(id, "INBOX", 1).unwrap();
        assert!(!cached.contains(&2));

        state.lock().unwrap().statuses.insert("INBOX".into(), FolderStatus { uidvalidity: 2, exists: 2 });
        sync_account(&mut source, &db, id, &SyncOptions { page_size: 20, ..Default::default() }).await.unwrap();
        assert!(db.cached_uids(id, "INBOX", 1).unwrap().is_empty());
        assert_eq!(db.cached_uids(id, "INBOX", 2).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn retry_helper_retries_then_succeeds_or_exhausts() {
        let attempts = Arc::new(Mutex::new(0));
        let result = retry_async(
            || {
                let attempts = attempts.clone();
                async move {
                    let mut count = attempts.lock().unwrap();
                    *count += 1;
                    if *count < 3 {
                        Err(AppError::network("temporary"))
                    } else {
                        Ok(*count)
                    }
                }
            },
            &[0, 0],
        )
        .await
        .unwrap();
        assert_eq!(result, 3);
        let attempts = Arc::new(Mutex::new(0));
        let result: AppResult<()> = retry_async(
            || {
                let attempts = attempts.clone();
                async move {
                    *attempts.lock().unwrap() += 1;
                    Err(AppError::network("still offline"))
                }
            },
            &[0, 0],
        )
        .await;
        assert!(result.is_err());
        assert_eq!(*attempts.lock().unwrap(), 3);
    }

    #[test]
    fn flag_delta_contains_add_and_remove_sets() {
        let (add, remove) = flags_for_update(&["\\Seen".into()], Some(false), Some(true));
        assert_eq!(add, vec!["\\Flagged"]);
        assert_eq!(remove, vec!["\\Seen"]);
    }
}
