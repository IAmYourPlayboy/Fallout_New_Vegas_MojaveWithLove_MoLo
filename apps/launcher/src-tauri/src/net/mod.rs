pub mod actor;
pub mod os_watch;
pub mod state;
pub mod ui_gate;
pub mod ws;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivitySnapshot {
    pub in_game: bool,
    pub edition: u8,
    pub location: Option<String>,
    pub player_name: Option<String>,
    pub level: Option<u32>,
}

pub trait ActivitySource: Send + Sync {
    fn poll_activity(&self) -> ActivitySnapshot;
}
