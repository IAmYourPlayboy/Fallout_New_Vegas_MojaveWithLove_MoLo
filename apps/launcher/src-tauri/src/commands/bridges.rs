use tauri::State;

use crate::bridges::plugins_manifest::{
    discover_sdk_plugins, trust_plugin_sha256, DiscoveredSdkPlugin,
};
use crate::profiles::{self, MoLoProfile};
use crate::state::AppState;

#[tauri::command]
pub async fn list_sdk_plugins(
    profile_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<DiscoveredSdkPlugin>, String> {
    let profiles_state =
        profiles::load_or_seed_profiles(&state.data_dir).map_err(|e| e.to_string())?;
    let active = profile_id
        .as_deref()
        .and_then(|id| profiles_state.profiles.iter().find(|p| p.id == id))
        .or_else(|| {
            profiles_state
                .profiles
                .iter()
                .find(|p| p.id == profiles_state.active_profile_id)
        });
    let dev_mode = active.map(|p| p.dev_mode).unwrap_or(false);
    discover_sdk_plugins(&state.data_dir, dev_mode).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn trust_sdk_plugin(
    plugin_id: String,
    sha256: String,
    profile_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<DiscoveredSdkPlugin>, String> {
    trust_plugin_sha256(&state.data_dir, &plugin_id, &sha256).map_err(|e| e.to_string())?;
    list_sdk_plugins(profile_id, state).await
}

#[tauri::command]
pub async fn set_profile_dev_mode(
    profile_id: String,
    dev_mode: bool,
    state: State<'_, AppState>,
) -> Result<MoLoProfile, String> {
    profiles::set_profile_dev_mode(&state.data_dir, &profile_id, dev_mode)
        .map_err(|e| e.to_string())
}
