use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Message(String),
    #[error("Ошибка локальной базы данных: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("Ошибка файловой системы: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка сериализации: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Защищённое хранилище ОС: {0}")]
    Secret(String),
    #[error("Сетевая ошибка: {0}")]
    Network(String),
}

impl AppError {
    pub fn msg(value: impl Into<String>) -> Self {
        Self::Message(value.into())
    }

    pub fn network(value: impl Into<String>) -> Self {
        Self::Network(value.into())
    }

    pub fn secret(value: impl Into<String>) -> Self {
        Self::Secret(value.into())
    }
}

pub type AppResult<T> = Result<T, AppError>;

impl From<keyring::Error> for AppError {
    fn from(value: keyring::Error) -> Self {
        // Do not include credential material in errors. keyring errors carry
        // platform diagnostics, not passwords.
        Self::Secret(value.to_string())
    }
}
