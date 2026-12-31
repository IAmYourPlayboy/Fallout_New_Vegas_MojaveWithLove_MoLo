use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::MoLoError;

pub const DEFAULT_CALLSIGN: &str = "Курьер";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialProfileConfig {
    #[serde(default = "default_callsign")]
    pub callsign: String,
    #[serde(default = "default_true")]
    pub share_game_activity: bool,
}

fn default_callsign() -> String {
    DEFAULT_CALLSIGN.to_string()
}

fn default_true() -> bool {
    true
}

impl Default for SocialProfileConfig {
    fn default() -> Self {
        Self {
            callsign: default_callsign(),
            share_game_activity: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub selected_installation_id: Option<String>,
    pub custom_paths: Vec<PathBuf>,
    #[serde(default)]
    pub social: SocialProfileConfig,
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("MojaveWithLove")
    } else {
        std::env::temp_dir().join("MojaveWithLove")
    }
}

pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.json")
}

pub fn normalize_windows_path_key(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
}

pub fn validate_social_profile(
    input: &SocialProfileConfig,
) -> Result<SocialProfileConfig, MoLoError> {
    let trimmed = input.callsign.trim();
    let char_count = trimmed.chars().count();
    if !(2..=24).contains(&char_count) {
        return Err(MoLoError::Validation(
            "Позывной должен содержать от 2 до 24 символов.".to_string(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(MoLoError::Validation(
            "Позывной не должен содержать управляющие символы.".to_string(),
        ));
    }
    Ok(SocialProfileConfig {
        callsign: trimmed.to_string(),
        share_game_activity: input.share_game_activity,
    })
}

pub fn validate_safe_single_segment_id(id: &str, label: &str) -> Result<(), MoLoError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(MoLoError::Validation(format!(
            "Некорректный идентификатор {label}."
        )));
    }
    Ok(())
}

pub fn atomic_write_bytes(path: &Path, content: &[u8]) -> Result<(), MoLoError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let unique = uuid::Uuid::new_v4();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_path = path.with_file_name(format!("{file_name}.{unique}.tmp"));

    if let Err(err) = fs::write(&tmp_path, content) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    // On Windows fs::rename fails if target exists in some environments; replace atomically via
    // MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows, fallback to rename elsewhere.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = tmp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let moved = unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if let Err(err) = moved {
            let _ = fs::remove_file(&tmp_path);
            return Err(std::io::Error::other(format!("MoveFileExW failed: {err}")).into());
        }
    }

    #[cfg(not(windows))]
    {
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    }

    Ok(())
}

pub fn atomic_write_string(path: &Path, content: &str) -> Result<(), MoLoError> {
    atomic_write_bytes(path, content.as_bytes())
}

pub fn load_config(data_dir: &Path) -> Result<LauncherConfig, MoLoError> {
    let path = config_path(data_dir);
    if !path.is_file() {
        return Ok(LauncherConfig::default());
    }
    let raw = fs::read_to_string(&path)?;
    let cfg = serde_json::from_str(&raw)?;
    Ok(cfg)
}

pub fn save_config(data_dir: &Path, cfg: &LauncherConfig) -> Result<(), MoLoError> {
    let json = serde_json::to_string_pretty(cfg)?;
    atomic_write_string(&config_path(data_dir), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_reloads_cyrillic_custom_paths() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cfg = LauncherConfig {
            selected_installation_id: Some("abc123".into()),
            custom_paths: vec![PathBuf::from(r"D:\Игры\Fallout New Vegas enplczru")],
            social: SocialProfileConfig::default(),
        };

        save_config(tmp.path(), &cfg).expect("save ok");
        let loaded = load_config(tmp.path()).expect("load ok");
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn atomic_write_overwrites_cleanly_without_leftover_tmp() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("nested").join("config.json");
        atomic_write_string(&target, "{\"a\":1}").expect("first write");
        atomic_write_string(&target, "{\"a\":2}").expect("second write");
        assert_eq!(fs::read_to_string(&target).expect("read"), "{\"a\":2}");
        let leftovers: Vec<_> = fs::read_dir(target.parent().expect("parent"))
            .expect("readdir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn validates_and_persists_social_profile_config() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let default_cfg = load_config(tmp.path()).expect("default");
        assert_eq!(default_cfg.social.callsign, "Курьер");
        assert!(default_cfg.social.share_game_activity);

        assert!(validate_social_profile(&SocialProfileConfig {
            callsign: " ".into(),
            share_game_activity: true,
        })
        .is_err());

        let valid = validate_social_profile(&SocialProfileConfig {
            callsign: "  Мишута_NV  ".into(),
            share_game_activity: false,
        })
        .expect("valid social");
        assert_eq!(valid.callsign, "Мишута_NV");
        assert!(!valid.share_game_activity);
    }
}
