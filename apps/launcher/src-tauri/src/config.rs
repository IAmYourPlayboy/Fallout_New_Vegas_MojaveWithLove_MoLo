use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::MoLoError;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub selected_installation_id: Option<String>,
    pub custom_paths: Vec<PathBuf>,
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
    fs::create_dir_all(data_dir)?;
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(config_path(data_dir), json)?;
    Ok(())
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
        };

        save_config(tmp.path(), &cfg).expect("save ok");
        let loaded = load_config(tmp.path()).expect("load ok");
        assert_eq!(loaded, cfg);
    }
}
