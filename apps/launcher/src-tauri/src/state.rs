use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use tokio::sync::Mutex;

use crate::bridges::activity_source::IpcBridgeActivitySource;
use crate::bridges::save_atlas::SaveAtlasService;
use crate::config::{default_data_dir, load_config};
use crate::discovery::GameInstallation;
use crate::fos::{default_saves_dir, FosActivitySource};
use crate::ipc::pipe_server::PipeSessionHandle;
use crate::launcher::bootstrap::{BridgeSnapshot, LaunchGuard};
use crate::net::actor::NetHandle;
use crate::net::ui_gate::UiGateHandle;

pub const EXIT_RUNNING: u8 = 0;
pub const EXIT_CLEANING_UP: u8 = 1;
pub const EXIT_READY: u8 = 2;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config_mu: StdMutex<()>,
    pub in_game: Arc<AtomicBool>,
    pub edition_wire: Arc<AtomicU8>,
    pub fos_source: Arc<FosActivitySource>,
    pub bridge_activity: Arc<IpcBridgeActivitySource<FosActivitySource>>,
    pub save_atlas: Arc<SaveAtlasService>,
    pub exit_state: Arc<AtomicU8>,
    pub pow_cancel: Arc<AtomicBool>,
    pub guard: Arc<Mutex<LaunchGuard>>,
    pub snapshot: Arc<Mutex<BridgeSnapshot>>,
    pub active_pipe: Arc<Mutex<Option<Arc<PipeSessionHandle>>>>,
    pub installations_cache: Arc<Mutex<Vec<GameInstallation>>>,
    pub net: OnceLock<NetHandle>,
    pub ui_gate: OnceLock<UiGateHandle>,
}

impl AppState {
    pub fn new() -> Self {
        let data_dir = default_data_dir();
        let initial_enc = load_config(&data_dir)
            .ok()
            .and_then(|c| c.social.fos_encoding);
        let in_game = Arc::new(AtomicBool::new(false));
        let edition_wire = Arc::new(AtomicU8::new(0));
        let fos_source = Arc::new(FosActivitySource::new(
            Arc::clone(&in_game),
            Arc::clone(&edition_wire),
            default_saves_dir(),
            initial_enc,
        ));
        let bridge_activity = Arc::new(IpcBridgeActivitySource::new(
            Arc::clone(&fos_source),
            Arc::clone(&edition_wire),
        ));
        let save_atlas = Arc::new(SaveAtlasService::new(data_dir.clone()));
        Self {
            data_dir,
            config_mu: StdMutex::new(()),
            in_game,
            edition_wire,
            fos_source,
            bridge_activity,
            save_atlas,
            exit_state: Arc::new(AtomicU8::new(EXIT_RUNNING)),
            pow_cancel: Arc::new(AtomicBool::new(false)),
            guard: Arc::new(Mutex::new(LaunchGuard::new())),
            snapshot: Arc::new(Mutex::new(BridgeSnapshot::default())),
            active_pipe: Arc::new(Mutex::new(None)),
            installations_cache: Arc::new(Mutex::new(Vec::new())),
            net: OnceLock::new(),
            ui_gate: OnceLock::new(),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}
