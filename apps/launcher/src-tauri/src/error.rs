use thiserror::Error;

#[derive(Debug, Error)]
pub enum MoLoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Invalid executable: {0}")]
    InvalidExecutable(String),

    #[error("Installation not found: {0}")]
    InstallationNotFound(String),

    #[error("Invalid IPC frame: {0}")]
    InvalidIpcFrame(String),

    #[error("Game session is already active")]
    AlreadyRunning,

    #[error("Engine is not connected")]
    NotConnected,

    #[error("Bootstrap failed: {0}")]
    BootstrapFailed(String),

    #[error("IPC handshake timed out: {0}")]
    HandshakeTimeout(String),

    #[error("Validation error: {0}")]
    Validation(String),
}
