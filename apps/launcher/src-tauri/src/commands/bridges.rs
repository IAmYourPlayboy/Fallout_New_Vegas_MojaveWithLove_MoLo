use tauri::State;

use crate::bridges::plugins_manifest::{
    discover_sdk_plugins, trust_plugin_sha256, DiscoveredSdkPlugin,
};
use crate::bridges::save_atlas::{RestoredSaveResult, SaveAtlasService, SaveAtlasSnapshot};
use crate::config::load_config;
use crate::fos::{codepage_from_pref, default_saves_dir};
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

#[tauri::command]
pub async fn get_save_atlas(state: State<'_, AppState>) -> Result<SaveAtlasSnapshot, String> {
    let saves_dir = default_saves_dir()
        .ok_or_else(|| "Не удалось определить каталог сохранений FalloutNV\\Saves".to_string())?;
    let encoding_pref = {
        let _lock = state
            .config_mu
            .lock()
            .map_err(|_| "Блокировка конфигурации повреждена".to_string())?;
        load_config(&state.data_dir)
            .ok()
            .and_then(|c| c.social.fos_encoding)
    };
    let cp = codepage_from_pref(encoding_pref.as_deref());
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let svc = SaveAtlasService::new(data_dir);
        svc.ingest_directory(&saves_dir, cp, None)
    })
    .await
    .map_err(|e| format!("Ошибка потока SaveAtlas: {e}"))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn tag_save_branch(
    node_id: String,
    tag: Option<String>,
    state: State<'_, AppState>,
) -> Result<SaveAtlasSnapshot, String> {
    let saves_dir = default_saves_dir()
        .ok_or_else(|| "Не удалось определить каталог сохранений FalloutNV\\Saves".to_string())?;
    let svc = SaveAtlasService::new(state.data_dir.clone());
    svc.tag_branch(&saves_dir, &node_id, tag)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_save_branch(
    node_id: String,
    target_stem: String,
    state: State<'_, AppState>,
) -> Result<RestoredSaveResult, String> {
    let saves_dir = default_saves_dir()
        .ok_or_else(|| "Не удалось определить каталог сохранений FalloutNV\\Saves".to_string())?;
    let svc = SaveAtlasService::new(state.data_dir.clone());
    svc.restore_branch(&node_id, &target_stem, &saves_dir)
        .map_err(|e| e.to_string())
}
