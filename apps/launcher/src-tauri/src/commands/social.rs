use tauri::State;

use crate::config::{load_config, save_config, validate_social_profile, SocialProfileConfig};
use crate::state::AppState;

#[tauri::command]
pub fn get_social_profile(state: State<'_, AppState>) -> Result<SocialProfileConfig, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    let cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    Ok(cfg.social)
}

#[tauri::command]
pub fn save_social_profile(
    profile: SocialProfileConfig,
    state: State<'_, AppState>,
) -> Result<SocialProfileConfig, String> {
    let validated = validate_social_profile(&profile).map_err(|e| e.to_string())?;
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    cfg.social = validated.clone();
    save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    Ok(validated)
}
