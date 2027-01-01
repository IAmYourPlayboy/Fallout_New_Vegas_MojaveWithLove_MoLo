use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::MoLoError;

pub const DEFAULT_CALLSIGN: &str = "Курьер";
pub const MAX_IGNORE_LIST_LEN: usize = 256;

/// Lossless `u64` <-> JSON decimal string serde helpers for WebView2 JS IPC (`> 2^53 - 1`),
/// backwards-compatible with legacy JSON numbers when deserializing persisted files.
pub mod u64_serde {
    use serde::{de, Deserialize, Deserializer, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum U64OrStr {
        Num(u64),
        Str(String),
    }

    fn parse_u64_or_str<E: de::Error>(v: U64OrStr) -> Result<u64, E> {
        match v {
            U64OrStr::Num(n) => Ok(n),
            U64OrStr::Str(s) => s
                .trim()
                .parse::<u64>()
                .map_err(|_| E::custom(format!("invalid u64 string: {s}"))),
        }
    }

    pub mod u64_str {
        use super::*;

        pub fn serialize<S: Serializer>(val: &u64, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_str(&val.to_string())
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
            parse_u64_or_str(U64OrStr::deserialize(d)?)
        }
    }

    pub mod opt_u64_str {
        use super::*;

        pub fn serialize<S: Serializer>(val: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
            match val {
                Some(v) => s.serialize_some(&v.to_string()),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
            let opt = Option::<U64OrStr>::deserialize(d)?;
            opt.map(parse_u64_or_str).transpose()
        }
    }

    pub mod vec_u64_str {
        use super::*;
        use serde::ser::SerializeSeq;

        pub fn serialize<S: Serializer>(vals: &[u64], s: S) -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(vals.len()))?;
            for v in vals {
                seq.serialize_element(&v.to_string())?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
            let raw = Vec::<U64OrStr>::deserialize(d)?;
            raw.into_iter().map(parse_u64_or_str).collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialProfileConfig {
    #[serde(default = "default_callsign")]
    pub callsign: String,
    #[serde(default = "default_true")]
    pub share_game_activity: bool,
    #[serde(default)]
    pub share_save_location: bool,
    #[serde(default = "default_true")]
    pub allow_invites: bool,
    #[serde(default = "default_true")]
    pub net_enabled: bool,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub fos_encoding: Option<String>,
    #[serde(default, with = "u64_serde::vec_u64_str")]
    pub ignore_list: Vec<u64>,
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
            share_save_location: false,
            allow_invites: true,
            net_enabled: true,
            server_url: None,
            fos_encoding: None,
            ignore_list: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherConfig {
    #[serde(default)]
    pub selected_installation_id: Option<String>,
    #[serde(default)]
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
    let callsign = molo_net_proto::sanitize::validate_callsign(&input.callsign).map_err(|_| {
        MoLoError::Validation(
            "Позывной должен содержать от 2 до 24 символов без ссылок, Bidi и управляющих символов."
                .to_string(),
        )
    })?;

    let server_url = match input.server_url.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(url) => {
            let parsed = crate::net::ws::validate_server_url(url).map_err(MoLoError::Validation)?;
            Some(parsed.canonical_url)
        }
    };

    let fos_encoding = match input.fos_encoding.as_deref().map(str::trim) {
        None | Some("") | Some("auto") | Some("AUTO") => None,
        Some(enc) => {
            let upper = enc.to_ascii_uppercase();
            if matches!(upper.as_str(), "CP1251" | "CP1250" | "CP1252") {
                Some(upper)
            } else {
                return Err(MoLoError::Validation(
                    "Поддерживаются кодировки сохранений: Авто, CP1251, CP1250 или CP1252."
                        .to_string(),
                ));
            }
        }
    };

    let mut seen = HashSet::new();
    let mut ignore_list = Vec::with_capacity(input.ignore_list.len().min(MAX_IGNORE_LIST_LEN));
    for &peer_id in &input.ignore_list {
        if peer_id != 0 && seen.insert(peer_id) {
            ignore_list.push(peer_id);
            if ignore_list.len() >= MAX_IGNORE_LIST_LEN {
                break;
            }
        }
    }

    Ok(SocialProfileConfig {
        callsign,
        share_game_activity: input.share_game_activity,
        share_save_location: input.share_save_location,
        allow_invites: input.allow_invites,
        net_enabled: input.net_enabled,
        server_url,
        fos_encoding,
        ignore_list,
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

pub fn atomic_write_bytes(
    path: &Path,
    content: &[u8],
    replace_existing: bool,
) -> Result<(), MoLoError> {
    if !replace_existing && path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("Refusing to overwrite existing file: {}", path.display()),
        )
        .into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let unique = uuid::Uuid::new_v4();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_path = path.with_file_name(format!("{file_name}.{unique}.tmp"));

    let write_res: std::io::Result<()> = (|| {
        let mut file = File::create(&tmp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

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
        let flags = if replace_existing {
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        } else {
            MOVEFILE_WRITE_THROUGH
        };
        let moved = unsafe { MoveFileExW(PCWSTR(src_w.as_ptr()), PCWSTR(dst_w.as_ptr()), flags) };
        if let Err(err) = moved {
            let _ = fs::remove_file(&tmp_path);
            return Err(std::io::Error::other(format!("MoveFileExW failed: {err}")).into());
        }
    }

    #[cfg(not(windows))]
    {
        if !replace_existing && path.exists() {
            let _ = fs::remove_file(&tmp_path);
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("Refusing to overwrite existing file: {}", path.display()),
            )
            .into());
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    }

    Ok(())
}

pub fn atomic_write_string(path: &Path, content: &str) -> Result<(), MoLoError> {
    atomic_write_bytes(path, content.as_bytes(), true)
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
    fn atomic_write_bytes_with_replace_existing_false_refuses_overwrite() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("Save1.fos");
        atomic_write_bytes(&target, b"live-save", false).expect("initial create ok");
        assert!(atomic_write_bytes(&target, b"clobber", false).is_err());
        assert_eq!(fs::read(&target).expect("read"), b"live-save");
        atomic_write_bytes(&target, b"replaced", true).expect("explicit replace ok");
        assert_eq!(fs::read(&target).expect("read"), b"replaced");
    }

    #[test]
    fn validates_and_persists_social_profile_config() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let default_cfg = load_config(tmp.path()).expect("default");
        assert_eq!(default_cfg.social.callsign, "Курьер");
        assert!(default_cfg.social.share_game_activity);

        assert!(validate_social_profile(&SocialProfileConfig {
            callsign: " ".into(),
            ..Default::default()
        })
        .is_err());

        let valid = validate_social_profile(&SocialProfileConfig {
            callsign: "  Мишута_NV  ".into(),
            share_game_activity: false,
            ..Default::default()
        })
        .expect("valid social");
        assert_eq!(valid.callsign, "Мишута_NV");
        assert!(!valid.share_game_activity);
    }

    #[test]
    fn phase0b_serde_default_and_proto_callsign_sanitization() {
        let empty: LauncherConfig = serde_json::from_str("{}").expect("empty object must default");
        assert_eq!(empty.social.callsign, "Курьер");
        assert!(empty.custom_paths.is_empty());

        let legacy: LauncherConfig = serde_json::from_str(
            r#"{"selected_installation_id":null,"custom_paths":[],"social":{"callsign":"Курьер","share_game_activity":true}}"#,
        )
        .expect("legacy v0.2 config must parse");
        assert!(!legacy.social.share_save_location);
        assert!(legacy.social.allow_invites);
        assert!(legacy.social.net_enabled);
        assert!(legacy.social.server_url.is_none());

        assert!(validate_social_profile(&SocialProfileConfig {
            callsign: "https://spam.ru".into(),
            ..Default::default()
        })
        .is_err());
        assert!(validate_social_profile(&SocialProfileConfig {
            callsign: "bad\u{202E}bidi".into(),
            ..Default::default()
        })
        .is_err());

        // Lossless 64-bit peer_id serialization (> 2^53 - 1) and backwards-compat numeric JSON parsing
        let large_id: u64 = 18_446_744_073_709_551_615;
        let prof = SocialProfileConfig {
            ignore_list: vec![42, large_id],
            ..Default::default()
        };
        let encoded = serde_json::to_string(&prof).expect("serialize");
        assert!(encoded.contains("\"18446744073709551615\""));
        let decoded: SocialProfileConfig = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded.ignore_list, vec![42, large_id]);
        let legacy_nums: SocialProfileConfig =
            serde_json::from_str(r#"{"ignore_list":[42, 99]}"#).expect("legacy numeric list");
        assert_eq!(legacy_nums.ignore_list, vec![42, 99]);
    }
}
