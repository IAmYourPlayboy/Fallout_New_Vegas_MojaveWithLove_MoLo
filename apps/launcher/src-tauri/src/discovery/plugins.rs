use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::MoLoError;

const KNOWN_DLC_TAGS: &[(&str, &str)] = &[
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginEntry {
    pub filename: String,
    pub size_bytes: u64,
    pub is_master: bool,
    pub is_active: bool,
    pub is_pcr_lang: bool,
    pub dlc_tag: Option<String>,
    pub load_order_index: Option<usize>,
}

pub fn default_plugins_txt_path() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .map(|local| PathBuf::from(local).join("FalloutNV").join("plugins.txt"))
}

fn parse_plugins_txt(path: &Path, existing_files: &HashSet<String>) -> HashMap<String, usize> {
    let mut active = HashMap::new();
    let Ok(bytes) = fs::read(path) else {
        return active;
    };
    let raw = String::from_utf8_lossy(&bytes);
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut names: Vec<String> = Vec::new();
    for line in clean.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        // Count ONLY files physically present in Data\ so phantom DLC lines don't skew load order
        if existing_files.contains(&lower) && !names.contains(&lower) {
            names.push(lower);
        }
    }
    // Reserve index 0 for FalloutNV.esm even if omitted from plugins.txt
    let start_idx = if names.iter().any(|n| n == "falloutnv.esm") {
        0usize
    } else if existing_files.contains("falloutnv.esm") {
        1usize
    } else {
        0usize
    };
    for (idx, lower) in (start_idx..).zip(names) {
        active.insert(lower, idx);
    }
    active
}

pub fn list_plugins_for_dir(
    install_dir: &Path,
    plugins_txt_path: Option<&Path>,
) -> Result<Vec<PluginEntry>, MoLoError> {
    let data_dir = install_dir.join("Data");
    if !data_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut raw_files: Vec<(String, String, u64, bool)> = Vec::new();
    let mut existing_set = HashSet::new();

    for entry in fs::read_dir(&data_dir)?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
        else {
            continue;
        };
        if !matches!(ext.as_str(), "esm" | "esp") {
            continue;
        }
        let Some(filename) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = filename.to_ascii_lowercase();
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let is_master = ext == "esm";
        existing_set.insert(lower.clone());
        raw_files.push((filename.to_string(), lower, size_bytes, is_master));
    }

    let active_map = plugins_txt_path
        .map(|p| parse_plugins_txt(p, &existing_set))
        .unwrap_or_default();

    let mut entries = Vec::with_capacity(raw_files.len());
    for (filename, lower, size_bytes, is_master) in raw_files {
        let is_pcr_lang = lower == "falloutnv_lang.esp";
        let dlc_tag = KNOWN_DLC_TAGS
            .iter()
            .find(|&&(f, _)| f == lower)
            .map(|&(_, tag)| tag.to_string());

        let mut load_order_index = active_map.get(&lower).copied();
        let is_active = if lower == "falloutnv.esm" {
            // FalloutNV.esm is implicitly loaded by the engine even if absent from plugins.txt
            if load_order_index.is_none() {
                load_order_index = Some(0);
            }
            true
        } else {
            load_order_index.is_some()
        };

        entries.push(PluginEntry {
            filename,
            size_bytes,
            is_master,
            is_active,
            is_pcr_lang,
            dlc_tag,
            load_order_index,
        });
    }

    entries.sort_by(|a, b| {
        let a_key = (
            a.load_order_index.unwrap_or(usize::MAX),
            !a.is_master,
            a.filename.to_ascii_lowercase(),
        );
        let b_key = (
            b.load_order_index.unwrap_or(usize::MAX),
            !b.is_master,
            b.filename.to_ascii_lowercase(),
        );
        a_key.cmp(&b_key)
    });

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cross_references_data_plugins_with_plugins_txt_read_only() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("Data");
        fs::create_dir_all(&data).expect("mkdir");
        fs::write(data.join("FalloutNV.esm"), b"123456").expect("base");
        fs::write(data.join("FalloutNV_lang.esp"), b"1234").expect("lang");
        fs::write(data.join("DeadMoney.esm"), b"12345").expect("dm");
        fs::write(data.join("CustomMod.esp"), b"12").expect("custom");

        let ptxt = tmp.path().join("plugins.txt");
        fs::write(
            &ptxt,
            "# Comment line\r\n\r\nfalloutnv.esm\r\nDeadMoney.esm\r\nFalloutNV_lang.esp\r\n",
        )
        .expect("ptxt");

        let entries = list_plugins_for_dir(tmp.path(), Some(&ptxt)).expect("list ok");
        assert_eq!(entries.len(), 4);

        let base = entries
            .iter()
            .find(|e| e.filename == "FalloutNV.esm")
            .expect("base");
        assert!(base.is_master && base.is_active);
        assert_eq!(base.load_order_index, Some(0));

        let dm = entries
            .iter()
            .find(|e| e.filename == "DeadMoney.esm")
            .expect("dm");
        assert_eq!(dm.dlc_tag.as_deref(), Some("DeadMoney"));
        assert!(dm.is_active);

        let lang = entries
            .iter()
            .find(|e| e.filename == "FalloutNV_lang.esp")
            .expect("lang");
        assert!(lang.is_pcr_lang && lang.is_active && !lang.is_master);

        let custom = entries
            .iter()
            .find(|e| e.filename == "CustomMod.esp")
            .expect("custom");
        assert!(!custom.is_active);
        assert_eq!(custom.load_order_index, None);
    }

    #[test]
    fn reserves_index_zero_for_implicit_falloutnv_esm_and_handles_non_utf8_plugins_txt() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("Data");
        fs::create_dir_all(&data).expect("mkdir");
        fs::write(data.join("FalloutNV.esm"), b"123").expect("base");
        fs::write(data.join("FalloutNV_lang.esp"), b"123").expect("lang");

        let ptxt = tmp.path().join("plugins.txt");
        // Omit FalloutNV.esm and include raw CP1251 comment bytes
        fs::write(
            &ptxt,
            b"# \xCA\xEE\xEC\xEC\xE5\xED\xF2\r\nFalloutNV_lang.esp\r\n",
        )
        .expect("ptxt");

        let entries = list_plugins_for_dir(tmp.path(), Some(&ptxt)).expect("list ok");
        let base = entries
            .iter()
            .find(|e| e.filename == "FalloutNV.esm")
            .expect("base");
        let lang = entries
            .iter()
            .find(|e| e.filename == "FalloutNV_lang.esp")
            .expect("lang");
        assert_eq!(base.load_order_index, Some(0));
        assert_eq!(lang.load_order_index, Some(1));
    }

    #[test]
    fn ignores_phantom_dlcs_in_plugins_txt_when_computing_load_order_index() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("Data");
        fs::create_dir_all(&data).expect("mkdir");
        fs::write(data.join("FalloutNV.esm"), b"base").expect("base");
        fs::write(data.join("FalloutNV_lang.esp"), b"lang").expect("lang");

        let ptxt = tmp.path().join("plugins.txt");
        let mut content = String::from("FalloutNV.esm\r\n");
        for i in 0..18 {
            content.push_str(&format!("PhantomDLC_{i}.esm\r\n"));
        }
        content.push_str("FalloutNV_lang.esp\r\n");
        fs::write(&ptxt, content).expect("ptxt");

        let entries = list_plugins_for_dir(tmp.path(), Some(&ptxt)).expect("list ok");
        assert_eq!(entries.len(), 2);
        let base = entries
            .iter()
            .find(|e| e.filename == "FalloutNV.esm")
            .expect("base");
        let lang = entries
            .iter()
            .find(|e| e.filename == "FalloutNV_lang.esp")
            .expect("lang");
        assert_eq!(base.load_order_index, Some(0));
        assert_eq!(lang.load_order_index, Some(1));
    }
}
