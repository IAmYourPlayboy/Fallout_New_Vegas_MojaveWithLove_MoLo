use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::discovery::pe::{inspect_exe, read_win32_file_version};
use crate::discovery::vdf::{
    parse_appmanifest_installdir, parse_epic_manifest_install_location, parse_library_folders_vdf,
};
use crate::error::MoLoError;

pub const KNOWN_STEAM_PCR_SHA256: &str =
    "40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa";

const KNOWN_DLCS: &[(&str, &str)] = &[
    ("deadmoney.esm", "DeadMoney"),
    ("honesthearts.esm", "HonestHearts"),
    ("oldworldblues.esm", "OldWorldBlues"),
    ("lonesomeroad.esm", "LonesomeRoad"),
    ("gunrunnersarsenal.esm", "GunRunnersArsenal"),
    ("classicpack.esm", "CouriersStash"),
    ("mercenarypack.esm", "CouriersStash"),
    ("tribalpack.esm", "CouriersStash"),
    ("caravanpack.esm", "CouriersStash"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edition {
    SteamPCR,
    SteamWW,
    GOG,
    Epic,
    Unknown,
}

impl Edition {
    pub fn as_str(&self) -> &'static str {
        match self {
            Edition::SteamPCR => "SteamPCR",
            Edition::SteamWW => "SteamWW",
            Edition::GOG => "GOG",
            Edition::Epic => "Epic",
            Edition::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XnvseInfo {
    pub installed: bool,
    pub loader_present: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub has_base_esm: bool,
    pub has_pcr_lang_esp: bool,
    pub dlcs: Vec<String>,
    pub all_plugins: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthLevel {
    Ok,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCheck {
    pub code: String,
    pub level: HealthLevel,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameInstallation {
    pub id: String,
    pub edition: Edition,
    pub steam_app_id: Option<u32>,
    pub steam_appid_txt_present: bool,
    pub install_path: String,
    pub exe_path: String,
    pub exe_version: Option<String>,
    pub exe_size_bytes: u64,
    pub exe_sha256: String,
    pub is_laa_4gb: bool,
    #[serde(default)]
    pub is_custom: bool,
    pub xnvse: XnvseInfo,
    pub capabilities: Capabilities,
    pub health_checks: Vec<HealthCheck>,
}

fn canonical_path_key(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
}

fn deterministic_id(path: &Path) -> String {
    let key = canonical_path_key(path);
    let digest = Sha256::digest(key.as_bytes());
    let mut out = String::with_capacity(16);
    for b in digest.iter().take(8) {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn read_steam_appid_txt(root: &Path) -> Option<u32> {
    let content = fs::read_to_string(root.join("steam_appid.txt")).ok()?;
    content.trim().parse::<u32>().ok()
}

fn resolve_edition(
    root: &Path,
    sha256: &str,
    appid_txt: Option<u32>,
    source_hint: Option<Edition>,
) -> (Edition, Option<u32>) {
    if let Some(id) = appid_txt {
        if id == 22490 {
            return (Edition::SteamPCR, Some(22490));
        }
        if id == 22380 {
            return (Edition::SteamWW, Some(22380));
        }
    }

    if sha256.eq_ignore_ascii_case(KNOWN_STEAM_PCR_SHA256) {
        return (Edition::SteamPCR, Some(22490));
    }

    if let Some(hint) = source_hint {
        let app_id = match hint {
            Edition::SteamPCR => Some(22490),
            Edition::SteamWW => Some(22380),
            _ => None,
        };
        return (hint, app_id);
    }

    let lower_path = root.to_string_lossy().to_lowercase();
    if lower_path.contains("enplczru") {
        return (Edition::SteamPCR, Some(22490));
    }
    if root.join("goggame-1454587428.info").exists() {
        return (Edition::GOG, None);
    }
    if root.join("EOSSDK-Win32-Shipping.dll").exists() {
        return (Edition::Epic, None);
    }
    if root.join("steam_api.dll").exists() {
        return (Edition::SteamWW, Some(22380));
    }

    (Edition::Unknown, None)
}

fn detect_xnvse(root: &Path) -> XnvseInfo {
    let dll = root.join("nvse_1_4.dll");
    let steam_loader = root.join("nvse_steam_loader.dll");
    let loader = root.join("nvse_loader.exe");
    let installed = dll.is_file() || steam_loader.is_file();
    let loader_present = loader.is_file();
    let version = if dll.is_file() {
        read_win32_file_version(&dll)
    } else if loader_present {
        read_win32_file_version(&loader)
    } else {
        None
    };

    XnvseInfo {
        installed,
        loader_present,
        version,
    }
}

fn scan_data_plugins(root: &Path) -> (Capabilities, Vec<HealthCheck>) {
    let data_dir = root.join("Data");
    let mut checks = Vec::new();
    let mut all_plugins = Vec::new();
    let mut has_base_esm = false;
    let mut has_pcr_lang_esp = false;
    let mut dlc_set = HashSet::new();
    let mut dlcs = Vec::new();

    if !data_dir.is_dir() {
        checks.push(HealthCheck {
            code: "DATA_MISSING".to_string(),
            level: HealthLevel::Error,
            message: "Папка Data не найдена внутри директории игры.".to_string(),
        });
        return (
            Capabilities {
                has_base_esm,
                has_pcr_lang_esp,
                dlcs,
                all_plugins,
            },
            checks,
        );
    }

    match fs::read_dir(&data_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase());
                if !matches!(ext.as_deref(), Some("esm") | Some("esp")) {
                    continue;
                }
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    let lower = name.to_ascii_lowercase();
                    if lower == "falloutnv.esm" {
                        has_base_esm = true;
                    } else if lower == "falloutnv_lang.esp" {
                        has_pcr_lang_esp = true;
                    }
                    for &(file_lc, dlc_name) in KNOWN_DLCS {
                        if lower == file_lc && dlc_set.insert(dlc_name) {
                            dlcs.push(dlc_name.to_string());
                        }
                    }
                    all_plugins.push(name.to_string());
                }
            }
        }
        Err(err) => {
            checks.push(HealthCheck {
                code: "DATA_UNREADABLE".to_string(),
                level: HealthLevel::Error,
                message: format!("Не удалось прочитать папку Data: {err}"),
            });
        }
    }

    all_plugins.sort_by_key(|p| p.to_ascii_lowercase());
    if !has_base_esm {
        checks.push(HealthCheck {
            code: "BASE_ESM_MISSING".to_string(),
            level: HealthLevel::Error,
            message: "Отсутствует базовый мастер-файл FalloutNV.esm.".to_string(),
        });
    }

    (
        Capabilities {
            has_base_esm,
            has_pcr_lang_esp,
            dlcs,
            all_plugins,
        },
        checks,
    )
}

#[cfg(windows)]
pub fn resolve_documents_dir() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const _));
            if let Some(path_str) = s {
                if !path_str.is_empty() {
                    return Some(PathBuf::from(path_str));
                }
            }
        }
    }
    std::env::var("USERPROFILE")
        .ok()
        .map(|p| PathBuf::from(p).join("Documents"))
}

#[cfg(not(windows))]
pub fn resolve_documents_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .map(|p| PathBuf::from(p).join("Documents"))
}

fn check_user_ini_exists() -> bool {
    if let Some(docs) = resolve_documents_dir() {
        let ini = docs.join("My Games").join("FalloutNV").join("Fallout.ini");
        return ini.is_file();
    }
    true
}

pub fn inspect_installation(
    path: &Path,
    source_hint: Option<Edition>,
) -> Result<GameInstallation, MoLoError> {
    let exe_path = path.join("FalloutNV.exe");
    if !exe_path.is_file() {
        return Err(MoLoError::InstallationNotFound(format!(
            "FalloutNV.exe not found in {}",
            path.display()
        )));
    }

    let (pe_opt, exe_error) = match inspect_exe(&exe_path) {
        Ok(pe) => (Some(pe), None),
        Err(MoLoError::InvalidExecutable(reason)) => (None, Some(reason)),
        Err(err) => return Err(err),
    };

    let appid_txt = read_steam_appid_txt(path);
    let steam_appid_txt_present = appid_txt.is_some();
    let sha256_str = pe_opt.as_ref().map(|p| p.sha256_hex.as_str()).unwrap_or("");
    let (edition, steam_app_id) = resolve_edition(path, sha256_str, appid_txt, source_hint);
    let xnvse = detect_xnvse(path);
    let (capabilities, mut health_checks) = scan_data_plugins(path);

    if let Some(reason) = exe_error {
        health_checks.insert(
            0,
            HealthCheck {
                code: "INVALID_EXECUTABLE".to_string(),
                level: HealthLevel::Error,
                message: format!(
                    "Файл FalloutNV.exe повреждён или не является корректным PE-файлом ({reason}). Проверьте целостность файлов игры."
                ),
            },
        );
    }

    let is_laa_4gb = pe_opt.as_ref().is_some_and(|p| p.is_laa_4gb);
    let exe_size_bytes = pe_opt
        .as_ref()
        .map(|p| p.size_bytes)
        .or_else(|| fs::metadata(&exe_path).ok().map(|m| m.len()))
        .unwrap_or(0);
    let exe_version = pe_opt.as_ref().and_then(|p| p.file_version.clone());
    let exe_sha256 = pe_opt
        .map(|p| p.sha256_hex)
        .unwrap_or_else(|| "0".repeat(64));

    if !is_laa_4gb && health_checks.iter().all(|c| c.code != "INVALID_EXECUTABLE") {
        health_checks.push(HealthCheck {
            code: "LAA_DISABLED".to_string(),
            level: HealthLevel::Warning,
            message: "Флаг 4GB LAA не активен (лимит 2 ГБ ОЗУ; для v0.1 допустимо, позже пригодится для графики M2).".to_string(),
        });
    }

    if !check_user_ini_exists() {
        health_checks.push(HealthCheck {
            code: "FALLOUT_INI_MISSING".to_string(),
            level: HealthLevel::Warning,
            message: "Не найден Fallout.ini в Документах — запустите стандартный лаунчер один раз."
                .to_string(),
        });
    }

    if edition == Edition::Unknown {
        health_checks.push(HealthCheck {
            code: "UNKNOWN_EDITION".to_string(),
            level: HealthLevel::Warning,
            message: "Неизвестный отпечаток бинарника — сканер сигнатур запустится в универсальном режиме.".to_string(),
        });
    }

    if health_checks.is_empty() {
        health_checks.push(HealthCheck {
            code: "READY".to_string(),
            level: HealthLevel::Ok,
            message: "Установка прошла все проверки и готова к запуску MoLo.".to_string(),
        });
    }

    let normalized_root = path
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_string();

    Ok(GameInstallation {
        id: deterministic_id(path),
        edition,
        steam_app_id,
        steam_appid_txt_present,
        install_path: normalized_root,
        exe_path: exe_path.to_string_lossy().to_string(),
        exe_version,
        exe_size_bytes,
        exe_sha256,
        is_laa_4gb,
        is_custom: false,
        xnvse,
        capabilities,
        health_checks,
    })
}

pub fn deduplicate_paths(
    paths: Vec<(PathBuf, Option<Edition>)>,
) -> Vec<(PathBuf, Option<Edition>)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (p, hint) in paths {
        let key = canonical_path_key(&p);
        if key.is_empty() {
            continue;
        }
        if seen.insert(key) {
            out.push((p, hint));
        }
    }
    out
}

#[cfg(windows)]
fn read_reg_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
    wow64_32: bool,
) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, KEY_READ, KEY_WOW64_32KEY, REG_SZ,
        REG_VALUE_TYPE,
    };

    let subkey_w: Vec<u16> = std::ffi::OsStr::new(subkey)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let val_w: Vec<u16> = std::ffi::OsStr::new(value_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let access = if wow64_32 {
        KEY_READ | KEY_WOW64_32KEY
    } else {
        KEY_READ
    };

    let mut hkey = HKEY::default();
    let open_rc = unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), 0, access, &mut hkey) };
    if open_rc.is_err() {
        return None;
    }

    let mut val_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let query_len = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        )
    };
    if query_len.is_err() || val_type != REG_SZ || byte_len < 2 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u8; byte_len as usize];
    let query_val = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if query_val.is_err() {
        return None;
    }

    let u16_slice: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&w| w != 0)
        .collect();
    let s = String::from_utf16_lossy(&u16_slice);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(windows)]
fn collect_system_candidates() -> Vec<(PathBuf, Option<Edition>)> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut candidates = Vec::new();

    // 1. Steam libraryfolders.vdf + appmanifest_22490 (PCR) / appmanifest_22380 (WW)
    let steam_root = read_reg_string(
        HKEY_CURRENT_USER,
        r"Software\Valve\Steam",
        "SteamPath",
        false,
    )
    .or_else(|| {
        read_reg_string(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Valve\Steam",
            "InstallPath",
            true,
        )
    });

    if let Some(steam_path) = steam_root {
        let steam_dir = PathBuf::from(&steam_path);
        let mut libraries = vec![steam_dir.clone()];
        let vdf_path = steam_dir.join("steamapps").join("libraryfolders.vdf");
        if let Ok(vdf) = fs::read_to_string(&vdf_path) {
            libraries.extend(parse_library_folders_vdf(&vdf));
        }

        for lib in libraries {
            let steamapps = lib.join("steamapps");
            for (appid, edition) in [(22490u32, Edition::SteamPCR), (22380u32, Edition::SteamWW)] {
                let acf_path = steamapps.join(format!("appmanifest_{appid}.acf"));
                if let Ok(acf) = fs::read_to_string(&acf_path) {
                    if let Some(dir) = parse_appmanifest_installdir(&acf) {
                        candidates.push((steamapps.join("common").join(dir), Some(edition)));
                    }
                }
            }
        }
    }

    // 2. Bethesda registry entry
    if let Some(path) = read_reg_string(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Bethesda Softworks\FalloutNV",
        "installed path",
        true,
    )
    .or_else(|| {
        read_reg_string(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Bethesda Softworks\FalloutNV",
            "installed path",
            false,
        )
    }) {
        candidates.push((PathBuf::from(path), None));
    }

    // 3. GOG Galaxy registry entry
    if let Some(path) = read_reg_string(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\GOG.com\Games\1454587428",
        "path",
        true,
    ) {
        candidates.push((PathBuf::from(path), Some(Edition::GOG)));
    }

    // 4. Epic Games Launcher manifests
    if let Ok(program_data) = std::env::var("ProgramData") {
        let manifests_dir = PathBuf::from(program_data)
            .join("Epic")
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests");
        if let Ok(entries) = fs::read_dir(&manifests_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("item") {
                    if let Ok(content) = fs::read_to_string(&p) {
                        if let Some(loc) = parse_epic_manifest_install_location(&content) {
                            candidates.push((loc, Some(Edition::Epic)));
                        }
                    }
                }
            }
        }
    }

    candidates
}

#[cfg(not(windows))]
fn collect_system_candidates() -> Vec<(PathBuf, Option<Edition>)> {
    Vec::new()
}

pub fn discover_all(custom_paths: &[PathBuf]) -> Vec<GameInstallation> {
    let system_candidates = collect_system_candidates();
    let system_keys: HashSet<String> = system_candidates
        .iter()
        .map(|(p, _)| canonical_path_key(p))
        .collect();

    let mut candidates = system_candidates;
    for p in custom_paths {
        candidates.push((p.clone(), None));
    }

    let unique = deduplicate_paths(candidates);
    let mut found = Vec::new();
    for (path, hint) in unique {
        if let Ok(mut inst) = inspect_installation(&path, hint) {
            let key = canonical_path_key(&path);
            inst.is_custom = !system_keys.contains(&key);
            found.push(inst);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::pe::build_synthetic_pe32;
    use std::fs;

    #[test]
    fn inspects_pcr_zero_dlc_installation_cleanly() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        fs::write(root.join("FalloutNV.exe"), build_synthetic_pe32(false)).expect("exe");
        fs::write(root.join("steam_appid.txt"), "22490").expect("appid");
        let data = root.join("Data");
        fs::create_dir(&data).expect("data dir");
        fs::write(data.join("FalloutNV.esm"), b"TES4").expect("esm");
        fs::write(data.join("FalloutNV_lang.esp"), b"TES4").expect("lang esp");

        let inst = inspect_installation(root, None).expect("inspect ok");
        assert_eq!(inst.edition, Edition::SteamPCR);
        assert_eq!(inst.steam_app_id, Some(22490));
        assert!(inst.steam_appid_txt_present);
        assert!(!inst.is_laa_4gb);
        assert!(inst.capabilities.has_base_esm);
        assert!(inst.capabilities.has_pcr_lang_esp);
        assert!(inst.capabilities.dlcs.is_empty());
        assert!(inst
            .health_checks
            .iter()
            .any(|c| c.code == "LAA_DISABLED" && c.level == HealthLevel::Warning));
    }

    #[test]
    fn missing_data_directory_emits_health_error_without_panicking() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        fs::write(root.join("FalloutNV.exe"), build_synthetic_pe32(true)).expect("exe");

        let inst = inspect_installation(root, Some(Edition::GOG)).expect("inspect ok");
        assert_eq!(inst.edition, Edition::GOG);
        assert!(inst.is_laa_4gb);
        assert!(!inst.capabilities.has_base_esm);
        assert!(inst
            .health_checks
            .iter()
            .any(|c| c.code == "DATA_MISSING" && c.level == HealthLevel::Error));
    }

    #[test]
    fn deduplicates_windows_paths_case_insensitively() {
        let res = deduplicate_paths(vec![
            (
                PathBuf::from(r"D:\SteamLibrary\Fallout New Vegas\"),
                Some(Edition::SteamPCR),
            ),
            (PathBuf::from(r"d:/steamlibrary/fallout new vegas"), None),
        ]);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].1, Some(Edition::SteamPCR));
    }

    #[test]
    fn corrupt_exe_surfaces_health_error_instead_of_vanishing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        fs::write(root.join("FalloutNV.exe"), b"CORRUPT_NOT_PE").expect("corrupt exe");
        let data = root.join("Data");
        fs::create_dir(&data).expect("data");
        fs::write(data.join("FalloutNV.esm"), b"TES4").expect("esm");

        let inst = inspect_installation(root, Some(Edition::SteamPCR))
            .expect("corrupt exe should return diagnostic installation instead of Err");
        assert!(inst
            .health_checks
            .iter()
            .any(|c| c.code == "INVALID_EXECUTABLE" && c.level == HealthLevel::Error));
    }
}
