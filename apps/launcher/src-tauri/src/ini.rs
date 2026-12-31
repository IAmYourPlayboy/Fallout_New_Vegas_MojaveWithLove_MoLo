use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{atomic_write_bytes, validate_safe_single_segment_id};
use crate::discovery::resolve_documents_dir;
use crate::error::MoLoError;
use crate::launcher::bootstrap::now_unix_ms;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameIniSettings {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub vsync: bool,
    pub world_fov: f32,
    pub first_person_fov: f32,
    pub disable_mouse_accel: bool,
    pub skip_intro_video: bool,
    pub background_audio: bool,
}

impl Default for GameIniSettings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fullscreen: true,
            vsync: true,
            world_fov: 75.0,
            first_person_fov: 55.0,
            disable_mouse_accel: false,
            skip_intro_video: false,
            background_audio: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IniBackupInfo {
    pub id: String,
    pub created_unix_ms: u64,
    pub has_fallout_ini: bool,
    pub has_fallout_prefs: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IniReadResponse {
    pub ini_dir: String,
    pub fallout_ini_present: bool,
    pub fallout_prefs_present: bool,
    pub settings: GameIniSettings,
    pub backups: Vec<IniBackupInfo>,
}

pub fn default_ini_dir() -> Result<PathBuf, MoLoError> {
    let docs = resolve_documents_dir().ok_or_else(|| {
        MoLoError::Validation("Не удалось определить папку Документы пользователя.".to_string())
    })?;
    Ok(docs.join("My Games").join("FalloutNV"))
}

fn backups_root(data_dir: &Path) -> PathBuf {
    data_dir.join("backups").join("ini")
}

fn get_ini_key(content: &str, target_section: &str, target_key: &str) -> Option<String> {
    let clean = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut current_section = String::new();
    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            current_section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if current_section.eq_ignore_ascii_case(target_section) {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(target_key) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn set_ini_key(content: &str, target_section: &str, target_key: &str, value: &str) -> String {
    let clean = content.strip_prefix('\u{feff}').unwrap_or(content);
    let newline = if clean.contains("\r\n") || clean.is_empty() {
        "\r\n"
    } else {
        "\n"
    };

    let mut lines: Vec<String> = clean
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if lines.last().is_some_and(|l| l.is_empty()) && clean.ends_with('\n') {
        lines.pop();
    }

    let mut found_section_end: Option<usize> = None;
    let mut in_target_section = false;

    for (idx, raw_line) in lines.iter_mut().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            if in_target_section {
                found_section_end = Some(idx);
                in_target_section = false;
            }
            let current_section = trimmed[1..trimmed.len() - 1].trim();
            if current_section.eq_ignore_ascii_case(target_section) {
                in_target_section = true;
            }
            continue;
        }
        if in_target_section
            && !trimmed.is_empty()
            && !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
        {
            if let Some((k, _)) = raw_line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(target_key) {
                    *raw_line = format!("{target_key}={value}");
                    let mut out = lines.join(newline);
                    out.push_str(newline);
                    return out;
                }
            }
        }
    }

    if in_target_section {
        let mut insert_at = lines.len();
        while insert_at > 0 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, format!("{target_key}={value}"));
    } else if let Some(sec_end) = found_section_end {
        let mut insert_at = sec_end;
        while insert_at > 0 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, format!("{target_key}={value}"));
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{target_section}]"));
        lines.push(format!("{target_key}={value}"));
    }

    let mut out = lines.join(newline);
    out.push_str(newline);
    out
}

fn parse_bool_ini(val: Option<String>, default: bool) -> bool {
    match val.as_deref() {
        Some("1") | Some("true") | Some("TRUE") => true,
        Some("0") | Some("false") | Some("FALSE") => false,
        _ => default,
    }
}

fn parse_settings(ini_content: &str, prefs_content: &str) -> GameIniSettings {
    let defaults = GameIniSettings::default();
    let width = get_ini_key(prefs_content, "Display", "iSize W")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&w| (640..=7680).contains(&w))
        .unwrap_or(defaults.width);
    let height = get_ini_key(prefs_content, "Display", "iSize H")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&h| (480..=4320).contains(&h))
        .unwrap_or(defaults.height);
    let fullscreen = parse_bool_ini(
        get_ini_key(prefs_content, "Display", "bFull Screen"),
        defaults.fullscreen,
    );
    let vsync = parse_bool_ini(
        get_ini_key(prefs_content, "Display", "iPresentInterval"),
        defaults.vsync,
    );
    let world_fov = get_ini_key(ini_content, "Display", "fDefaultWorldFOV")
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|&f| (55.0..=120.0).contains(&f))
        .unwrap_or(defaults.world_fov);
    let first_person_fov = get_ini_key(ini_content, "Display", "fDefault1stPersonFOV")
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|&f| (45.0..=110.0).contains(&f))
        .unwrap_or(defaults.first_person_fov);

    let accel_base = get_ini_key(ini_content, "Controls", "fForegroundMouseAccelBase")
        .and_then(|v| v.parse::<f32>().ok());
    let accel_top = get_ini_key(ini_content, "Controls", "fForegroundMouseAccelTop")
        .and_then(|v| v.parse::<f32>().ok());
    let disable_mouse_accel =
        matches!((accel_base, accel_top), (Some(a), Some(b)) if a == 0.0 && b == 0.0);

    let skip_intro_video = match get_ini_key(ini_content, "General", "SIntroMovie") {
        Some(v) => v.trim().is_empty(),
        None => defaults.skip_intro_video,
    };

    let background_audio = parse_bool_ini(
        get_ini_key(ini_content, "Audio", "bPlayAudioInBackground"),
        defaults.background_audio,
    );

    GameIniSettings {
        width,
        height,
        fullscreen,
        vsync,
        world_fov,
        first_person_fov,
        disable_mouse_accel,
        skip_intro_video,
        background_audio,
    }
}

pub fn list_ini_backups_in_dir(data_dir: &Path) -> Result<Vec<IniBackupInfo>, MoLoError> {
    let root = backups_root(data_dir);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&root)?.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let Some(id) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let created_unix_ms = id
            .split('_')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        out.push(IniBackupInfo {
            id: id.to_string(),
            created_unix_ms,
            has_fallout_ini: p.join("Fallout.ini").is_file(),
            has_fallout_prefs: p.join("FalloutPrefs.ini").is_file(),
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.created_unix_ms));
    Ok(out)
}

fn create_backup_if_any(ini_dir: &Path, data_dir: &Path) -> Result<(), MoLoError> {
    let ini_path = ini_dir.join("Fallout.ini");
    let prefs_path = ini_dir.join("FalloutPrefs.ini");
    if !ini_path.is_file() && !prefs_path.is_file() {
        return Ok(());
    }
    let ts = now_unix_ms();
    let short_uid = &uuid::Uuid::new_v4().to_string()[..8];
    let backup_dir = backups_root(data_dir).join(format!("{ts}_{short_uid}"));
    fs::create_dir_all(&backup_dir)?;
    if ini_path.is_file() {
        fs::copy(&ini_path, backup_dir.join("Fallout.ini"))?;
    }
    if prefs_path.is_file() {
        fs::copy(&prefs_path, backup_dir.join("FalloutPrefs.ini"))?;
    }
    Ok(())
}

fn bytes_to_latin1(bytes: &[u8]) -> String {
    let clean = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    clean.iter().map(|&b| char::from(b)).collect()
}

fn latin1_to_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u8).collect()
}

pub fn read_game_ini_in_dir(ini_dir: &Path, data_dir: &Path) -> Result<IniReadResponse, MoLoError> {
    let ini_path = ini_dir.join("Fallout.ini");
    let prefs_path = ini_dir.join("FalloutPrefs.ini");
    let fallout_ini_present = ini_path.is_file();
    let fallout_prefs_present = prefs_path.is_file();

    let ini_raw = if fallout_ini_present {
        bytes_to_latin1(&fs::read(&ini_path)?)
    } else {
        String::new()
    };
    let prefs_raw = if fallout_prefs_present {
        bytes_to_latin1(&fs::read(&prefs_path)?)
    } else {
        String::new()
    };

    Ok(IniReadResponse {
        ini_dir: ini_dir.to_string_lossy().to_string(),
        fallout_ini_present,
        fallout_prefs_present,
        settings: parse_settings(&ini_raw, &prefs_raw),
        backups: list_ini_backups_in_dir(data_dir)?,
    })
}

pub fn save_game_ini_in_dir(
    ini_dir: &Path,
    data_dir: &Path,
    settings: &GameIniSettings,
) -> Result<IniReadResponse, MoLoError> {
    if !(640..=7680).contains(&settings.width) || !(480..=4320).contains(&settings.height) {
        return Err(MoLoError::Validation(
            "Недопустимое разрешение экрана (640x480 .. 7680x4320).".to_string(),
        ));
    }
    if !(55.0..=120.0).contains(&settings.world_fov)
        || !(45.0..=110.0).contains(&settings.first_person_fov)
    {
        return Err(MoLoError::Validation(
            "FOV должен быть в безопасных пределах (55..120 мир, 45..110 от первого лица)."
                .to_string(),
        ));
    }

    let ini_path = ini_dir.join("Fallout.ini");
    let prefs_path = ini_dir.join("FalloutPrefs.ini");

    // Read raw bytes via lossless 1:1 Latin-1 mapping so both UTF-8 and Windows-1251 comments survive intact
    let mut ini_content = if ini_path.is_file() {
        bytes_to_latin1(&fs::read(&ini_path)?)
    } else {
        String::new()
    };
    let mut prefs_content = if prefs_path.is_file() {
        bytes_to_latin1(&fs::read(&prefs_path)?)
    } else {
        String::new()
    };

    create_backup_if_any(ini_dir, data_dir)?;
    fs::create_dir_all(ini_dir)?;

    ini_content = set_ini_key(
        &ini_content,
        "Display",
        "fDefaultWorldFOV",
        &format!("{:.1}", settings.world_fov),
    );
    ini_content = set_ini_key(
        &ini_content,
        "Display",
        "fDefault1stPersonFOV",
        &format!("{:.1}", settings.first_person_fov),
    );
    ini_content = set_ini_key(
        &ini_content,
        "General",
        "SIntroMovie",
        if settings.skip_intro_video {
            ""
        } else {
            "Fallout INTRO Vsk.bik"
        },
    );
    ini_content = set_ini_key(
        &ini_content,
        "Audio",
        "bPlayAudioInBackground",
        if settings.background_audio { "1" } else { "0" },
    );

    if settings.disable_mouse_accel {
        ini_content = set_ini_key(&ini_content, "Controls", "fForegroundMouseAccelBase", "0");
        ini_content = set_ini_key(&ini_content, "Controls", "fForegroundMouseAccelTop", "0");
        ini_content = set_ini_key(&ini_content, "Controls", "fForegroundMouseAccelFactor", "0");
        ini_content = set_ini_key(&ini_content, "Controls", "fForegroundMouseBase", "0");
    } else {
        ini_content = set_ini_key(
            &ini_content,
            "Controls",
            "fForegroundMouseAccelBase",
            "0.0000",
        );
        ini_content = set_ini_key(
            &ini_content,
            "Controls",
            "fForegroundMouseAccelTop",
            "0.0250",
        );
        ini_content = set_ini_key(
            &ini_content,
            "Controls",
            "fForegroundMouseAccelFactor",
            "0.0050",
        );
        ini_content = set_ini_key(&ini_content, "Controls", "fForegroundMouseBase", "0.0000");
    }

    prefs_content = set_ini_key(
        &prefs_content,
        "Display",
        "iSize W",
        &settings.width.to_string(),
    );
    prefs_content = set_ini_key(
        &prefs_content,
        "Display",
        "iSize H",
        &settings.height.to_string(),
    );
    prefs_content = set_ini_key(
        &prefs_content,
        "Display",
        "bFull Screen",
        if settings.fullscreen { "1" } else { "0" },
    );
    prefs_content = set_ini_key(
        &prefs_content,
        "Display",
        "iPresentInterval",
        if settings.vsync { "1" } else { "0" },
    );

    atomic_write_bytes(&ini_path, &latin1_to_bytes(&ini_content))?;
    atomic_write_bytes(&prefs_path, &latin1_to_bytes(&prefs_content))?;

    read_game_ini_in_dir(ini_dir, data_dir)
}

pub fn restore_ini_backup_in_dir(
    ini_dir: &Path,
    data_dir: &Path,
    backup_id: &str,
) -> Result<IniReadResponse, MoLoError> {
    validate_safe_single_segment_id(backup_id, "резервной копии INI")?;
    let backup_dir = backups_root(data_dir).join(backup_id);
    if !backup_dir.is_dir() {
        return Err(MoLoError::Validation(format!(
            "Резервная копия {backup_id} не найдена."
        )));
    }
    fs::create_dir_all(ini_dir)?;
    let bak_ini = backup_dir.join("Fallout.ini");
    let bak_prefs = backup_dir.join("FalloutPrefs.ini");
    if bak_ini.is_file() {
        let bytes = fs::read(&bak_ini)?;
        atomic_write_bytes(&ini_dir.join("Fallout.ini"), &bytes)?;
    }
    if bak_prefs.is_file() {
        let bytes = fs::read(&bak_prefs)?;
        atomic_write_bytes(&ini_dir.join("FalloutPrefs.ini"), &bytes)?;
    }
    read_game_ini_in_dir(ini_dir, data_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn preserves_comments_order_crlf_and_bom_when_updating_ini() {
        let original = "\u{feff}; User comment\r\n[General]\r\nSIntroMovie=Fallout INTRO Vsk.bik\r\nKeepMe=42\r\n\r\n[Display]\r\nfDefaultWorldFOV=75.0000\r\n";
        let updated = set_ini_key(original, "Display", "fDefaultWorldFOV", "90.0");
        let updated = set_ini_key(&updated, "General", "SIntroMovie", "");
        let updated = set_ini_key(&updated, "Controls", "fForegroundMouseAccelBase", "0");

        assert!(updated.contains("; User comment\r\n"));
        assert!(updated.contains("KeepMe=42\r\n"));
        assert!(updated.contains("fDefaultWorldFOV=90.0\r\n"));
        assert!(updated.contains("SIntroMovie=\r\n"));
        assert!(updated.contains("[Controls]\r\nfForegroundMouseAccelBase=0\r\n"));
        assert!(!updated.starts_with('\u{feff}'));
    }

    #[test]
    fn handles_missing_ini_dir_cleanly_without_panicking() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ini_dir = tmp.path().join("My Games").join("FalloutNV");
        let data_dir = tmp.path().join("MoLoData");
        let resp = read_game_ini_in_dir(&ini_dir, &data_dir).expect("read ok");
        assert!(!resp.fallout_ini_present);
        assert!(!resp.fallout_prefs_present);
    }

    #[test]
    fn creates_backup_on_save_and_restores_verbatim() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ini_dir = tmp.path().join("ini");
        let data_dir = tmp.path().join("data");
        fs::create_dir_all(&ini_dir).expect("mkdir");

        let orig_ini = "[General]\r\nSIntroMovie=Fallout INTRO Vsk.bik\r\n[Display]\r\nfDefaultWorldFOV=75.0\r\n";
        let orig_prefs =
            "[Display]\r\niSize W=1280\r\niSize H=720\r\nbFull Screen=1\r\niPresentInterval=1\r\n";
        fs::write(ini_dir.join("Fallout.ini"), orig_ini).expect("write ini");
        fs::write(ini_dir.join("FalloutPrefs.ini"), orig_prefs).expect("write prefs");

        let desired = GameIniSettings {
            width: 2560,
            height: 1440,
            fullscreen: false,
            vsync: false,
            world_fov: 90.0,
            first_person_fov: 70.0,
            disable_mouse_accel: true,
            skip_intro_video: true,
            background_audio: true,
        };

        let saved = save_game_ini_in_dir(&ini_dir, &data_dir, &desired).expect("save ok");
        assert_eq!(saved.settings.width, 2560);
        assert_eq!(saved.settings.height, 1440);
        assert!(!saved.settings.fullscreen);
        assert!(saved.settings.disable_mouse_accel);
        assert!(saved.settings.skip_intro_video);
        assert!(!saved.backups.is_empty());

        let backup_id = saved.backups[0].id.clone();
        let restored =
            restore_ini_backup_in_dir(&ini_dir, &data_dir, &backup_id).expect("restore ok");
        assert_eq!(restored.settings.width, 1280);
        assert_eq!(
            fs::read_to_string(ini_dir.join("Fallout.ini")).expect("read"),
            orig_ini
        );
        assert_eq!(
            fs::read_to_string(ini_dir.join("FalloutPrefs.ini")).expect("read"),
            orig_prefs
        );
    }

    #[test]
    fn preserves_cp1251_bytes_resets_mouse_accel_and_blocks_unsafe_backup_ids() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ini_dir = tmp.path().join("ini");
        let data_dir = tmp.path().join("data");
        fs::create_dir_all(&ini_dir).expect("mkdir");

        // Raw Windows-1251 comment bytes (non-UTF-8)
        let cp1251_comment: &[u8] = b"; \xCA\xEE\xEC\xEC\xE5\xED\xF2\xE0\xF0\xE8\xE9 CP1251\r\n";
        let mut orig_bytes = Vec::new();
        orig_bytes.extend_from_slice(cp1251_comment);
        orig_bytes.extend_from_slice(b"[Display]\r\nfDefaultWorldFOV=75.0\r\n");
        fs::write(ini_dir.join("Fallout.ini"), &orig_bytes).expect("write cp1251");

        let mut desired = GameIniSettings {
            world_fov: 90.0,
            disable_mouse_accel: true,
            ..Default::default()
        };
        let saved = save_game_ini_in_dir(&ini_dir, &data_dir, &desired).expect("save cp1251 ok");
        assert_eq!(saved.settings.world_fov, 90.0);
        assert!(saved.settings.disable_mouse_accel);

        let updated_bytes = fs::read(ini_dir.join("Fallout.ini")).expect("read bytes");
        assert!(updated_bytes.starts_with(cp1251_comment));

        // Toggling disable_mouse_accel back to false must restore all 4 keys
        desired.disable_mouse_accel = false;
        let _ = save_game_ini_in_dir(&ini_dir, &data_dir, &desired).expect("reset accel ok");
        let reset_text = bytes_to_latin1(&fs::read(ini_dir.join("Fallout.ini")).expect("read"));
        assert_eq!(
            get_ini_key(&reset_text, "Controls", "fForegroundMouseAccelTop").as_deref(),
            Some("0.0250")
        );
        assert_eq!(
            get_ini_key(&reset_text, "Controls", "fForegroundMouseAccelFactor").as_deref(),
            Some("0.0050")
        );
        assert_eq!(
            get_ini_key(&reset_text, "Controls", "fForegroundMouseBase").as_deref(),
            Some("0.0000")
        );

        // Restore original CP1251 backup verbatim
        let backup_id = saved.backups[0].id.clone();
        let _ = restore_ini_backup_in_dir(&ini_dir, &data_dir, &backup_id).expect("restore ok");
        assert_eq!(
            fs::read(ini_dir.join("Fallout.ini")).expect("read"),
            orig_bytes
        );

        // Unsafe Windows path-traversal / ADS backup IDs must be rejected
        for bad in [".", "..", "C:evil", "a:ads", "..\\evil", "sub/dir", ""] {
            assert!(
                restore_ini_backup_in_dir(&ini_dir, &data_dir, bad).is_err(),
                "Expected backup_id={bad:?} to be rejected"
            );
        }
    }
}
