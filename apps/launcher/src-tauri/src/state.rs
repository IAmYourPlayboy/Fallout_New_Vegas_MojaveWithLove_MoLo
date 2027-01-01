use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::Mutex;

use crate::config::default_data_dir;
use crate::discovery::GameInstallation;
use crate::ipc::pipe_server::PipeSessionHandle;
use crate::launcher::bootstrap::{BridgeSnapshot, LaunchGuard};

pub const EXIT_RUNNING: u8 = 0;
pub const EXIT_CLEANING_UP: u8 = 1;
pub const EXIT_READY: u8 = 2;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config_mu: StdMutex<()>,
    pub in_game: Arc<AtomicBool>,
    pub exit_state: Arc<AtomicU8>,
    pub pow_cancel: Arc<AtomicBool>,
    pub guard: Arc<Mutex<LaunchGuard>>,
    pub snapshot: Arc<Mutex<BridgeSnapshot>>,
    pub active_pipe: Arc<Mutex<Option<Arc<PipeSessionHandle>>>>,
    pub installations_cache: Arc<Mutex<Vec<GameInstallation>>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            data_dir: default_data_dir(),
            config_mu: StdMutex::new(()),
            in_game: Arc::new(AtomicBool::new(false)),
            exit_state: Arc::new(AtomicU8::new(EXIT_RUNNING)),
            pow_cancel: Arc::new(AtomicBool::new(false)),
            guard: Arc::new(Mutex::new(LaunchGuard::new())),
            snapshot: Arc::new(Mutex::new(BridgeSnapshot::default())),
            active_pipe: Arc::new(Mutex::new(None)),
            installations_cache: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}
