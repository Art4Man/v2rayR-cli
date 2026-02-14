use thiserror::Error;

#[derive(Error, Debug)]
pub enum AppError {
    #[error("Server not found: {0}")]
    ServerNotFound(String),

    #[error("Subscription not found: {0}")]
    SubscriptionNotFound(String),

    #[error("No active server selected")]
    NoActiveServer,

    #[error("Xray-core not found. Install with: v2rayn core install")]
    CoreNotFound,

    #[error("Xray-core is not running")]
    CoreNotRunning,

    #[error("Xray-core is already running (PID: {0})")]
    CoreAlreadyRunning(u32),

    #[error("Xray-core failed to start: {0}")]
    CoreStartFailed(String),

    #[error("Invalid share link: {0}")]
    InvalidShareLink(String),

    #[error("Invalid protocol: {0}")]
    InvalidProtocol(String),

    #[error("Config error: {0}")]
    ConfigError(String),

    #[error("Storage error: {0}")]
    StorageError(String),

    #[error("Network error: {0}")]
    NetworkError(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    SerdeJson(#[from] serde_json::Error),

    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, AppError>;
