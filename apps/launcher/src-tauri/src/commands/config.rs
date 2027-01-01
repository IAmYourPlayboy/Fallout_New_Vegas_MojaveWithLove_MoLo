use tauri::State;

use crate::ini::{
    default_ini_dir, list_ini_backups_in_dir, read_game_ini_in_dir, restore_ini_backup_in_dir,
    save_game_ini_in_dir, GameIniSettings, IniBackupInfo, IniReadResponse,
};
use crate::profiles::{
    self, CreateProfileRequest, MoLoProfile, ProfilesState, UpdateProfileRequest,
};
use crate::state::AppState;

#[tauri::command]
pub fn list_profiles(state: State<'_, AppState>) -> Result<ProfilesState, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    profiles::load_or_seed_profiles(&state.data_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_profile(
    req: CreateProfileRequest,
    state: State<'_, AppState>,
) -> Result<MoLoProfile, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    profiles::create_profile(&state.data_dir, req).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_profile(
    req: UpdateProfileRequest,
    state: State<'_, AppState>,
) -> Result<MoLoProfile, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    profiles::update_profile(&state.data_dir, req).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_profile(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<ProfilesState, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    profiles::delete_profile(&state.data_dir, &profile_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_active_profile(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<ProfilesState, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    profiles::set_active_profile(&state.data_dir, &profile_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_game_ini(state: State<'_, AppState>) -> Result<IniReadResponse, String> {
    let ini_dir = default_ini_dir().map_err(|e| e.to_string())?;
    read_game_ini_in_dir(&ini_dir, &state.data_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_game_ini(
    settings: GameIniSettings,
    state: State<'_, AppState>,
) -> Result<IniReadResponse, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    let ini_dir = default_ini_dir().map_err(|e| e.to_string())?;
    save_game_ini_in_dir(&ini_dir, &state.data_dir, &settings).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_ini_backups(state: State<'_, AppState>) -> Result<Vec<IniBackupInfo>, String> {
    list_ini_backups_in_dir(&state.data_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_ini_backup(
    backup_id: String,
    state: State<'_, AppState>,
) -> Result<IniReadResponse, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    let ini_dir = default_ini_dir().map_err(|e| e.to_string())?;
    restore_ini_backup_in_dir(&ini_dir, &state.data_dir, &backup_id).map_err(|e| e.to_string())
}
