use crate::error::{AppError, AppResult};

const SERVICE: &str = "ru.neun.mail";

fn account_name(account_id: i64) -> String {
    format!("account:{account_id}")
}

/// On Android the keyring crate has no built-in backend; android-keyring uses
/// the Android Keystore + EncryptedSharedPreferences (via JNI/NDK context).
pub fn init_platform_store() {
    #[cfg(target_os = "android")]
    if let Err(error) = android_keyring::set_android_keyring_credential_builder() {
        eprintln!("Android keyring backend is unavailable: {error}");
    }
}

fn entry(account_id: i64) -> AppResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, &account_name(account_id))
        .map_err(|e| AppError::secret(format!("Защищённое хранилище недоступно: {e}")))
}

pub fn save_password(account_id: i64, password: &str) -> AppResult<()> {
    entry(account_id)?
        .set_password(password)
        .map_err(|e| AppError::secret(format!("Не удалось сохранить пароль в хранилище ОС: {e}")))
}

pub fn load_password(account_id: i64) -> AppResult<String> {
    entry(account_id)?
        .get_password()
        .map_err(|e| {
            AppError::secret(format!(
                "Не удалось получить пароль из хранилища ОС: {e}. Возможно, учётная запись была изменена или защищённое хранилище заблокировано."
            ))
        })
        .and_then(|value| {
            if value.is_empty() {
                Err(AppError::secret("В защищённом хранилище нет пароля для этой учётной записи."))
            } else {
                Ok(value)
            }
        })
}

pub fn delete_password(account_id: i64) {
    if let Ok(entry) = entry(account_id) {
        // NotFound is expected for accounts created before the secret was set.
        let _ = entry.delete_credential();
    }
}

/// Blocking keyring work is isolated from the async runtime.
pub async fn save_password_async(account_id: i64, password: String) -> AppResult<()> {
    tokio::task::spawn_blocking(move || save_password(account_id, &password))
        .await
        .map_err(|_| AppError::secret("Сохранение пароля было прервано."))?
}

pub async fn load_password_async(account_id: i64) -> AppResult<String> {
    tokio::task::spawn_blocking(move || load_password(account_id))
        .await
        .map_err(|_| AppError::secret("Чтение пароля было прервано."))?
}

pub async fn delete_password_async(account_id: i64) {
    let _ = tokio::task::spawn_blocking(move || delete_password(account_id)).await;
}
