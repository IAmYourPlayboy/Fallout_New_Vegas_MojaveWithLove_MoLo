use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{atomic_write_string, validate_safe_single_segment_id};
use crate::error::MoLoError;

const DEFAULT_PROFILE_NAME: &str = "Стандартный";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoLoProfile {
    pub id: String,
    pub name: String,
    pub installation_id: Option<String>,
    pub log_level: String,
    pub modules: BTreeMap<String, bool>,
    pub extra_args: Vec<String>,
    pub launch_count: u64,
    pub last_launched_unix_ms: Option<u64>,
    #[serde(default)]
    pub dev_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilesState {
    pub active_profile_id: String,
    pub profiles: Vec<MoLoProfile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateProfileRequest {
    pub name: String,
    pub clone_from_id: Option<String>,
    pub installation_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProfileRequest {
    pub id: String,
    pub name: String,
    pub installation_id: Option<String>,
    pub log_level: String,
    pub modules: BTreeMap<String, bool>,
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub dev_mode: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
struct CoreRuntimeConfigFile<'a> {
    log_level: &'a str,
    modules: &'a BTreeMap<String, bool>,
}

pub fn profiles_path(data_dir: &Path) -> PathBuf {
    data_dir.join("profiles.json")
}

fn default_modules() -> BTreeMap<String, bool> {
    let mut mods = BTreeMap::new();
    mods.insert("CoreHeartbeat".to_string(), true);
    mods
}

fn validate_profile_name(name: &str) -> Result<String, MoLoError> {
    let trimmed = name.trim();
    let count = trimmed.chars().count();
    if !(1..=64).contains(&count) {
        return Err(MoLoError::Validation(
            "Название профиля должно содержать от 1 до 64 символов.".to_string(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(MoLoError::Validation(
            "Название профиля не должно содержать управляющие символы.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn normalize_log_level(level: &str) -> Result<String, MoLoError> {
    let lower = level.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "debug" | "info" | "warn" | "error") {
        Ok(lower)
    } else {
        Err(MoLoError::Validation(format!(
            "Недопустимый уровень логирования: {level}"
        )))
    }
}

fn save_profiles_state(data_dir: &Path, state: &ProfilesState) -> Result<(), MoLoError> {
    let json = serde_json::to_string_pretty(state)?;
    atomic_write_string(&profiles_path(data_dir), &json)
}

pub fn load_or_seed_profiles(data_dir: &Path) -> Result<ProfilesState, MoLoError> {
    let path = profiles_path(data_dir);
    if path.is_file() {
        let raw = fs::read_to_string(&path)?;
        let mut state: ProfilesState = serde_json::from_str(&raw)?;
        if !state.profiles.is_empty() {
            if !state
                .profiles
                .iter()
                .any(|p| p.id == state.active_profile_id)
            {
                state.active_profile_id = state.profiles[0].id.clone();
                save_profiles_state(data_dir, &state)?;
            }
            return Ok(state);
        }
    }

    let id = uuid::Uuid::new_v4().to_string();
    let default_profile = MoLoProfile {
        id: id.clone(),
        name: DEFAULT_PROFILE_NAME.to_string(),
        installation_id: None,
        log_level: "info".to_string(),
        modules: default_modules(),
        extra_args: Vec::new(),
        launch_count: 0,
        last_launched_unix_ms: None,
        dev_mode: false,
    };
    let state = ProfilesState {
        active_profile_id: id,
        profiles: vec![default_profile],
    };
    save_profiles_state(data_dir, &state)?;
    Ok(state)
}

pub fn create_profile(
    data_dir: &Path,
    req: CreateProfileRequest,
) -> Result<MoLoProfile, MoLoError> {
    let name = validate_profile_name(&req.name)?;
    let mut state = load_or_seed_profiles(data_dir)?;

    let source = req
        .clone_from_id
        .as_deref()
        .and_then(|cid| state.profiles.iter().find(|p| p.id == cid));

    let profile = MoLoProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        installation_id: req
            .installation_id
            .or_else(|| source.and_then(|s| s.installation_id.clone())),
        log_level: source
            .map(|s| s.log_level.clone())
            .unwrap_or_else(|| "info".to_string()),
        modules: source
            .map(|s| s.modules.clone())
            .unwrap_or_else(default_modules),
        extra_args: source.map(|s| s.extra_args.clone()).unwrap_or_default(),
        launch_count: 0,
        last_launched_unix_ms: None,
        dev_mode: source.map(|s| s.dev_mode).unwrap_or(false),
    };

    state.profiles.push(profile.clone());
    save_profiles_state(data_dir, &state)?;
    Ok(profile)
}

pub fn update_profile(
    data_dir: &Path,
    req: UpdateProfileRequest,
) -> Result<MoLoProfile, MoLoError> {
    let name = validate_profile_name(&req.name)?;
    let log_level = normalize_log_level(&req.log_level)?;
    let mut state = load_or_seed_profiles(data_dir)?;

    let target = state
        .profiles
        .iter_mut()
        .find(|p| p.id == req.id)
        .ok_or_else(|| MoLoError::Validation(format!("Профиль {} не найден.", req.id)))?;

    target.name = name;
    target.installation_id = req.installation_id;
    target.log_level = log_level;
    target.modules = req.modules;
    target.extra_args = req
        .extra_args
        .into_iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    if let Some(dm) = req.dev_mode {
        target.dev_mode = dm;
    }

    let updated = target.clone();
    save_profiles_state(data_dir, &state)?;
    Ok(updated)
}

pub fn set_profile_dev_mode(
    data_dir: &Path,
    profile_id: &str,
    dev_mode: bool,
) -> Result<MoLoProfile, MoLoError> {
    let mut state = load_or_seed_profiles(data_dir)?;
    let target = state
        .profiles
        .iter_mut()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| MoLoError::Validation(format!("Профиль {profile_id} не найден.")))?;
    target.dev_mode = dev_mode;
    let updated = target.clone();
    save_profiles_state(data_dir, &state)?;
    Ok(updated)
}

pub fn delete_profile(data_dir: &Path, profile_id: &str) -> Result<ProfilesState, MoLoError> {
    validate_safe_single_segment_id(profile_id, "профиля")?;
    let mut state = load_or_seed_profiles(data_dir)?;
    if state.profiles.len() <= 1 {
        return Err(MoLoError::Validation(
            "Нельзя удалить последний оставшийся профиль.".to_string(),
        ));
    }
    let before_len = state.profiles.len();
    state.profiles.retain(|p| p.id != profile_id);
    if state.profiles.len() == before_len {
        return Err(MoLoError::Validation(format!(
            "Профиль {profile_id} не найден."
        )));
    }
    if state.active_profile_id == profile_id {
        state.active_profile_id = state.profiles[0].id.clone();
    }
    save_profiles_state(data_dir, &state)?;
    let profile_dir = data_dir.join("profiles").join(profile_id);
    let _ = fs::remove_dir_all(profile_dir);
    Ok(state)
}

pub fn set_active_profile(data_dir: &Path, profile_id: &str) -> Result<ProfilesState, MoLoError> {
    let mut state = load_or_seed_profiles(data_dir)?;
    if !state.profiles.iter().any(|p| p.id == profile_id) {
        return Err(MoLoError::Validation(format!(
            "Профиль {profile_id} не найден."
        )));
    }
    state.active_profile_id = profile_id.to_string();
    save_profiles_state(data_dir, &state)?;
    Ok(state)
}

pub fn record_profile_launch(
    data_dir: &Path,
    profile_id: &str,
    launched_at_unix_ms: u64,
) -> Result<(), MoLoError> {
    let mut state = load_or_seed_profiles(data_dir)?;
    if let Some(p) = state.profiles.iter_mut().find(|p| p.id == profile_id) {
        p.launch_count = p.launch_count.saturating_add(1);
        p.last_launched_unix_ms = Some(launched_at_unix_ms);
        save_profiles_state(data_dir, &state)?;
    }
    Ok(())
}

pub fn write_profile_runtime_config(
    data_dir: &Path,
    profile: &MoLoProfile,
) -> Result<PathBuf, MoLoError> {
    validate_safe_single_segment_id(&profile.id, "профиля")?;
    let path = data_dir
        .join("profiles")
        .join(&profile.id)
        .join("molo.config.json");
    let cfg = CoreRuntimeConfigFile {
        log_level: &profile.log_level,
        modules: &profile.modules,
    };
    let json = serde_json::to_string_pretty(&cfg)?;
    atomic_write_string(&path, &json)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_default_profile_on_empty_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let state = load_or_seed_profiles(tmp.path()).expect("seed ok");
        assert_eq!(state.profiles.len(), 1);
        assert_eq!(state.profiles[0].name, "Стандартный");
        assert_eq!(state.profiles[0].log_level, "info");
        assert_eq!(state.profiles[0].modules.get("CoreHeartbeat"), Some(&true));
        assert_eq!(state.active_profile_id, state.profiles[0].id);
    }

    #[test]
    fn creates_updates_deletes_and_guards_last_profile() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let initial = load_or_seed_profiles(tmp.path()).expect("seed ok");
        let default_id = initial.profiles[0].id.clone();

        // Cannot delete last remaining profile
        assert!(delete_profile(tmp.path(), &default_id).is_err());

        // Reject whitespace name
        assert!(create_profile(
            tmp.path(),
            CreateProfileRequest {
                name: "   ".into(),
                clone_from_id: None,
                installation_id: None,
            }
        )
        .is_err());

        let created = create_profile(
            tmp.path(),
            CreateProfileRequest {
                name: "Выживание (Хардкор)".into(),
                clone_from_id: Some(default_id.clone()),
                installation_id: Some("pcr-001".into()),
            },
        )
        .expect("create ok");
        assert_eq!(created.name, "Выживание (Хардкор)");

        let mut mods = BTreeMap::new();
        mods.insert("CoreHeartbeat".into(), false);
        let updated = update_profile(
            tmp.path(),
            UpdateProfileRequest {
                id: created.id.clone(),
                name: "Выживание v2".into(),
                installation_id: Some("pcr-001".into()),
                log_level: "debug".into(),
                modules: mods,
                extra_args: vec![],
                dev_mode: Some(true),
            },
        )
        .expect("update ok");
        assert!(updated.dev_mode);
        assert_eq!(updated.log_level, "debug");
        assert_eq!(updated.modules.get("CoreHeartbeat"), Some(&false));

        let cfg_path = write_profile_runtime_config(tmp.path(), &updated).expect("write cfg");
        let raw = std::fs::read_to_string(&cfg_path).expect("read cfg");
        let val: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(val["log_level"], "debug");
        assert_eq!(val["modules"]["CoreHeartbeat"], false);

        // Set active to created, then delete it -> active must reassign to default_id
        set_active_profile(tmp.path(), &created.id).expect("set active");
        let after_del = delete_profile(tmp.path(), &created.id).expect("delete ok");
        assert_eq!(after_del.profiles.len(), 1);
        assert_eq!(after_del.active_profile_id, default_id);

        // Unsafe profile_id values must be rejected before any filesystem join
        for bad in [".", "..", "C:evil", "..\\evil", "a:ads"] {
            assert!(delete_profile(tmp.path(), bad).is_err());
            let mut bad_prof = updated.clone();
            bad_prof.id = bad.to_string();
            assert!(write_profile_runtime_config(tmp.path(), &bad_prof).is_err());
        }
    }
}
