use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{atomic_write_bytes, atomic_write_string, validate_safe_single_segment_id};
use crate::error::MoLoError;
use crate::fos::{extract_fos_preview_png, read_fos_header_file};

pub const DEFAULT_MAX_BACKUP_COUNT: usize = 50;
pub const DEFAULT_MAX_BACKUP_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveEdgeKind {
    Xnvse,
    HeaderMonotonic,
    Unlinked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveAtlasNode {
    pub id: String,
    pub filename: String,
    pub player_name: String,
    pub player_title: String,
    pub player_level: i32,
    pub location: String,
    pub playtime: String,
    pub save_number: u32,
    pub modified_unix_ms: u64,
    pub has_nvse_cosave: bool,
    pub parent_id: Option<String>,
    pub edge_kind: SaveEdgeKind,
    pub branch_tag: Option<String>,
    pub thumb_path: Option<String>,
    #[serde(default)]
    pub thumb_data_url: Option<String>,
    pub backup_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SaveAtlasSnapshot {
    pub saves_dir: String,
    pub nodes: Vec<SaveAtlasNode>,
    pub total_backup_bytes: u64,
    pub backup_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoredSaveResult {
    pub target_fos_path: String,
    pub target_nvse_path: Option<String>,
    pub write_order: Vec<String>,
    pub suppressed_names: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct SaveAtlasLimits {
    pub max_backups: usize,
    pub max_bytes: u64,
}

impl Default for SaveAtlasLimits {
    fn default() -> Self {
        Self {
            max_backups: DEFAULT_MAX_BACKUP_COUNT,
            max_bytes: DEFAULT_MAX_BACKUP_BYTES,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedAtlas {
    #[serde(default)]
    nodes: BTreeMap<String, SaveAtlasNode>,
    #[serde(default)]
    branch_tags: BTreeMap<String, String>,
    #[serde(default)]
    xnvse_parents: BTreeMap<String, String>,
}

fn read_shared_bytes(path: &Path) -> Result<Vec<u8>, MoLoError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
        opts.share_mode(7);
    }
    let mut f = opts.open(path)?;
    let mut out = Vec::new();
    f.read_to_end(&mut out)?;
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Validates that `node_id` is strictly a 64-char lowercase hex SHA-256 (CRITICAL #3 path traversal guard).
pub fn validate_sha256_node_id(node_id: &str) -> Result<(), MoLoError> {
    if node_id.len() != 64
        || !node_id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(MoLoError::Validation(format!(
            "Некорректный идентификатор сохранения '{node_id}' (ожидается 64-символьный hex SHA-256)."
        )));
    }
    Ok(())
}

fn encode_base64_std(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn load_thumb_data_url(thumb_path: &Path) -> Option<String> {
    let bytes = fs::read(thumb_path).ok()?;
    if bytes.len() > 2 * 1024 * 1024 {
        return None;
    }
    Some(format!(
        "data:image/png;base64,{}",
        encode_base64_std(&bytes)
    ))
}

fn nvse_cosave_for_fos(fos_path: &Path) -> PathBuf {
    fos_path.with_extension("nvse")
}

/// Returns `true` if a watcher filename notification MUST be ignored (e.g. `*.tmp`, `*.bak`,
/// non-save extensions, or files currently suppressed by our own restore).
pub fn should_ignore_watcher_filename(name: &str, suppressed: &BTreeSet<String>) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.ends_with(".tmp") || lower.ends_with(".bak") {
        return true;
    }
    if !(lower.ends_with(".fos") || lower.ends_with(".nvse")) {
        return true;
    }
    suppressed.contains(&lower)
}

pub struct SaveAtlasService {
    data_dir: PathBuf,
    limits: SaveAtlasLimits,
    write_mu: Mutex<()>,
    suppression_set: Mutex<BTreeSet<String>>,
}

impl SaveAtlasService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_limits(data_dir, SaveAtlasLimits::default())
    }

    pub fn with_limits(data_dir: PathBuf, limits: SaveAtlasLimits) -> Self {
        Self {
            data_dir,
            limits,
            write_mu: Mutex::new(()),
            suppression_set: Mutex::new(BTreeSet::new()),
        }
    }

    pub fn atlas_json_path(&self) -> PathBuf {
        self.data_dir.join("save-atlas.json")
    }

    pub fn thumb_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("thumbs")
    }

    pub fn backup_ring_dir(&self) -> PathBuf {
        self.data_dir.join("backups").join("save-atlas")
    }

    pub fn is_suppressed(&self, filename: &str) -> bool {
        let lower = filename.trim().to_ascii_lowercase();
        self.suppression_set
            .lock()
            .map(|s| s.contains(&lower))
            .unwrap_or(false)
    }

    pub fn should_ignore_watch_event(&self, filename: &str) -> bool {
        let guard = self.suppression_set.lock();
        match guard {
            Ok(set) => should_ignore_watcher_filename(filename, &set),
            Err(_) => true,
        }
    }

    pub fn clear_suppressed(&self, filename: &str) {
        if let Ok(mut set) = self.suppression_set.lock() {
            set.remove(&filename.trim().to_ascii_lowercase());
        }
    }

    fn load_persisted(&self) -> PersistedAtlas {
        let p = self.atlas_json_path();
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(parsed) = serde_json::from_str::<PersistedAtlas>(&raw) {
                return parsed;
            }
        }
        PersistedAtlas::default()
    }

    fn save_persisted(&self, state: &PersistedAtlas) -> Result<(), MoLoError> {
        let json = serde_json::to_string_pretty(state)?;
        atomic_write_string(&self.atlas_json_path(), &json)
    }

    fn enforce_backup_ring_limits(&self, state: &mut PersistedAtlas) -> Result<(), MoLoError> {
        let ring_dir = self.backup_ring_dir();
        if !ring_dir.is_dir() {
            return Ok(());
        }

        // Collect existing backup folders sorted oldest-first by modified_unix_ms
        let mut entries: Vec<(String, u64, u64)> = Vec::new();
        for entry in fs::read_dir(&ring_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let mut dir_bytes = 0u64;
            if let Ok(sub) = fs::read_dir(&path) {
                for f in sub.flatten() {
                    if let Ok(m) = f.metadata() {
                        dir_bytes = dir_bytes.saturating_add(m.len());
                    }
                }
            }
            let ts = state
                .nodes
                .get(id)
                .map(|n| n.modified_unix_ms)
                .unwrap_or_else(|| {
                    entry
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0)
                });
            entries.push((id.to_string(), ts, dir_bytes));
        }

        entries.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        let mut total_count = entries.len();
        let mut total_bytes: u64 = entries.iter().map(|e| e.2).sum();

        for (id, _, sz) in entries {
            if total_count <= self.limits.max_backups && total_bytes <= self.limits.max_bytes {
                break;
            }
            let _ = fs::remove_dir_all(ring_dir.join(&id));
            state.nodes.remove(&id);
            total_count = total_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(sz);
        }

        Ok(())
    }

    fn build_snapshot(&self, saves_dir: &Path, state: &PersistedAtlas) -> SaveAtlasSnapshot {
        let mut nodes: Vec<SaveAtlasNode> = state.nodes.values().cloned().collect();
        // Sort chronologically for deterministic monotonic edge derivation
        nodes.sort_by(|a, b| {
            a.save_number
                .cmp(&b.save_number)
                .then_with(|| a.modified_unix_ms.cmp(&b.modified_unix_ms))
                .then_with(|| a.id.cmp(&b.id))
        });

        let mut last_by_player: BTreeMap<String, (u32, String)> = BTreeMap::new();
        for node in &mut nodes {
            if let Some(tag) = state.branch_tags.get(&node.id) {
                node.branch_tag = Some(tag.clone());
            }
            if let Some(xnvse_parent) = state.xnvse_parents.get(&node.id) {
                if state.nodes.contains_key(xnvse_parent) && xnvse_parent != &node.id {
                    node.parent_id = Some(xnvse_parent.clone());
                    node.edge_kind = SaveEdgeKind::Xnvse;
                }
            }
            if node.parent_id.is_none() {
                let pkey = node.player_name.to_lowercase();
                if let Some((prev_num, prev_id)) = last_by_player.get(&pkey) {
                    if node.save_number > *prev_num && prev_id != &node.id {
                        node.parent_id = Some(prev_id.clone());
                        node.edge_kind = SaveEdgeKind::HeaderMonotonic;
                    } else {
                        node.edge_kind = SaveEdgeKind::Unlinked;
                    }
                } else {
                    node.edge_kind = SaveEdgeKind::Unlinked;
                }
            }
            last_by_player.insert(
                node.player_name.to_lowercase(),
                (node.save_number, node.id.clone()),
            );
        }

        // Display newest first in UI
        nodes.sort_by(|a, b| {
            b.modified_unix_ms
                .cmp(&a.modified_unix_ms)
                .then_with(|| b.save_number.cmp(&a.save_number))
        });

        let total_backup_bytes: u64 = nodes.iter().map(|n| n.backup_size_bytes).sum();
        let backup_count = nodes.len();
        SaveAtlasSnapshot {
            saves_dir: saves_dir.to_string_lossy().to_string(),
            nodes,
            total_backup_bytes,
            backup_count,
        }
    }

    pub fn ingest_directory(
        &self,
        saves_dir: &Path,
        codepage: u32,
        xnvse_parent_hint: Option<(&str, &str)>,
    ) -> Result<SaveAtlasSnapshot, MoLoError> {
        let _guard = self
            .write_mu
            .lock()
            .map_err(|_| MoLoError::Validation("SaveAtlas mutex poisoned".to_string()))?;

        let mut state = self.load_persisted();
        if let Some((child_id, parent_id)) = xnvse_parent_hint {
            state
                .xnvse_parents
                .insert(child_id.to_string(), parent_id.to_string());
        }

        if saves_dir.is_dir() {
            let thumb_dir = self.thumb_cache_dir();
            let ring_dir = self.backup_ring_dir();
            fs::create_dir_all(&thumb_dir)?;
            fs::create_dir_all(&ring_dir)?;

            for entry in fs::read_dir(saves_dir)? {
                let entry = entry?;
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = fname.to_ascii_lowercase();
                if !lower.ends_with(".fos") || lower.ends_with(".tmp") || lower.ends_with(".bak") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let Ok(header) = read_fos_header_file(&path, codepage) else {
                    continue;
                };
                let Ok(fos_bytes) = read_shared_bytes(&path) else {
                    continue;
                };
                let id = sha256_hex(&fos_bytes);
                let backup_dir = ring_dir.join(&id);
                let backup_fos = backup_dir.join("save.fos");
                let backup_nvse = backup_dir.join("save.nvse");
                if !backup_fos.is_file() {
                    atomic_write_bytes(&backup_fos, &fos_bytes, true)?;
                }

                let mut backup_size = fos_bytes.len() as u64;
                let cosave_src = nvse_cosave_for_fos(&path);
                let mut has_nvse = false;
                if cosave_src.is_file() {
                    if let Ok(nvse_bytes) = read_shared_bytes(&cosave_src) {
                        if !backup_nvse.is_file() {
                            atomic_write_bytes(&backup_nvse, &nvse_bytes, true)?;
                        }
                        backup_size = backup_size.saturating_add(nvse_bytes.len() as u64);
                        has_nvse = true;
                    }
                } else if backup_nvse.is_file() {
                    has_nvse = true;
                    if let Ok(m) = fs::metadata(&backup_nvse) {
                        backup_size = backup_size.saturating_add(m.len());
                    }
                }

                let thumb_file = extract_fos_preview_png(&path, &thumb_dir, codepage).ok();
                let thumb_data_url = thumb_file.as_deref().and_then(load_thumb_data_url);
                let thumb_path = thumb_file.map(|p| p.to_string_lossy().to_string());

                let modified_unix_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);

                let existing_tag = state
                    .branch_tags
                    .get(&id)
                    .cloned()
                    .or_else(|| state.nodes.get(&id).and_then(|n| n.branch_tag.clone()));

                state.nodes.insert(
                    id.clone(),
                    SaveAtlasNode {
                        id,
                        filename: fname.to_string(),
                        player_name: header.player_name,
                        player_title: header.player_title,
                        player_level: header.player_level,
                        location: header.location,
                        playtime: header.playtime,
                        save_number: header.save_number,
                        modified_unix_ms,
                        has_nvse_cosave: has_nvse,
                        parent_id: None,
                        edge_kind: SaveEdgeKind::Unlinked,
                        branch_tag: existing_tag,
                        thumb_path,
                        thumb_data_url,
                        backup_size_bytes: backup_size,
                    },
                );
            }
        }

        self.enforce_backup_ring_limits(&mut state)?;
        let snapshot = self.build_snapshot(saves_dir, &state);
        self.save_persisted(&state)?;
        Ok(snapshot)
    }

    pub fn tag_branch(
        &self,
        saves_dir: &Path,
        node_id: &str,
        tag: Option<String>,
    ) -> Result<SaveAtlasSnapshot, MoLoError> {
        validate_sha256_node_id(node_id)?;
        let _guard = self
            .write_mu
            .lock()
            .map_err(|_| MoLoError::Validation("SaveAtlas mutex poisoned".to_string()))?;
        let mut state = self.load_persisted();
        if !state.nodes.contains_key(node_id) {
            return Err(MoLoError::Validation(format!(
                "Сохранение '{node_id}' не найдено в Атласе."
            )));
        }
        match tag.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            Some(clean) => {
                if clean.chars().count() > 48 {
                    return Err(MoLoError::Validation(
                        "Тег ветки должен быть не длиннее 48 символов.".to_string(),
                    ));
                }
                state.branch_tags.insert(node_id.to_string(), clean.clone());
                if let Some(n) = state.nodes.get_mut(node_id) {
                    n.branch_tag = Some(clean);
                }
            }
            None => {
                state.branch_tags.remove(node_id);
                if let Some(n) = state.nodes.get_mut(node_id) {
                    n.branch_tag = None;
                }
            }
        }
        let snapshot = self.build_snapshot(saves_dir, &state);
        self.save_persisted(&state)?;
        Ok(snapshot)
    }

    /// Atomically restores a backed-up save branch into a NEW save slot (`<target_stem>.fos`),
    /// writing `<target_stem>.nvse` STRICTLY BEFORE `<target_stem>.fos` with `replace_existing = false`
    /// so an existing live `.fos` can NEVER be overwritten, and adding both filenames to the
    /// watcher suppression set to prevent feedback loops.
    pub fn restore_branch(
        &self,
        node_id: &str,
        target_stem: &str,
        saves_dir: &Path,
    ) -> Result<RestoredSaveResult, MoLoError> {
        validate_sha256_node_id(node_id)?;
        let _guard = self
            .write_mu
            .lock()
            .map_err(|_| MoLoError::Validation("SaveAtlas mutex poisoned".to_string()))?;

        let raw_stem = target_stem.trim();
        let stripped = raw_stem
            .strip_suffix(".fos")
            .or_else(|| raw_stem.strip_suffix(".FOS"))
            .unwrap_or(raw_stem);
        validate_safe_single_segment_id(stripped, "сохранения")?;

        let backup_dir = self.backup_ring_dir().join(node_id);
        let backup_fos = backup_dir.join("save.fos");
        let backup_nvse = backup_dir.join("save.nvse");
        if !backup_fos.is_file() {
            return Err(MoLoError::Validation(format!(
                "Резервная копия '{node_id}' отсутствует на диске."
            )));
        }

        let fos_name = format!("{stripped}.fos");
        let nvse_name = format!("{stripped}.nvse");
        let dst_fos = saves_dir.join(&fos_name);
        let dst_nvse = saves_dir.join(&nvse_name);

        // Pre-check to guarantee live save is never touched even before atomic_write_bytes(replace_existing=false)
        if dst_fos.exists() {
            return Err(MoLoError::Validation(format!(
                "Файл '{}' уже существует — перезапись живого сохранения запрещена.",
                fos_name
            )));
        }

        let fos_bytes = fs::read(&backup_fos)?;
        let nvse_bytes = if backup_nvse.is_file() {
            Some(fs::read(&backup_nvse)?)
        } else {
            None
        };

        // Add BOTH names to watcher suppression set BEFORE writing!
        let mut suppressed = Vec::new();
        {
            let mut set = self
                .suppression_set
                .lock()
                .map_err(|_| MoLoError::Validation("Suppression mutex poisoned".to_string()))?;
            if nvse_bytes.is_some() {
                set.insert(nvse_name.to_ascii_lowercase());
                suppressed.push(nvse_name.clone());
            }
            set.insert(fos_name.to_ascii_lowercase());
            suppressed.push(fos_name.clone());
        }

        let mut write_order = Vec::new();
        let mut wrote_nvse = false;

        // CRITICAL (Spec v10 §5 / F2): write `<new_name>.nvse` STRICTLY BEFORE `<new_name>.fos`!
        if let Some(ref nb) = nvse_bytes {
            atomic_write_bytes(&dst_nvse, nb, false)?;
            wrote_nvse = true;
            write_order.push(nvse_name.clone());
        }

        if let Err(err) = atomic_write_bytes(&dst_fos, &fos_bytes, false) {
            if wrote_nvse {
                let _ = fs::remove_file(&dst_nvse);
            }
            return Err(err);
        }
        write_order.push(fos_name.clone());

        Ok(RestoredSaveResult {
            target_fos_path: dst_fos.to_string_lossy().to_string(),
            target_nvse_path: wrote_nvse.then(|| dst_nvse.to_string_lossy().to_string()),
            write_order,
            suppressed_names: suppressed,
        })
    }
}

/// Spawns a debounced Windows `ReadDirectoryChangesW` watcher on `saves_dir` (IMPORTANT #5),
/// ignoring `*.tmp`, `*.bak`, and self-restored filenames in `suppression_set`.
#[cfg(windows)]
pub fn spawn_saves_directory_watcher(
    service: std::sync::Arc<SaveAtlasService>,
    saves_dir: PathBuf,
    codepage: u32,
) {
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_INFORMATION,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    std::thread::spawn(move || {
        if !saves_dir.is_dir() {
            return;
        }
        let wide_dir: Vec<u16> = saves_dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dir_handle = unsafe {
            CreateFileW(
                PCWSTR(wide_dir.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        };
        let Ok(handle) = dir_handle else {
            return;
        };
        if handle == INVALID_HANDLE_VALUE {
            return;
        }

        let mut buf = vec![0u32; 4096];
        let mut bytes_returned = 0u32;
        loop {
            let ok = unsafe {
                ReadDirectoryChangesW(
                    handle,
                    buf.as_mut_ptr() as *mut _,
                    (buf.len() * std::mem::size_of::<u32>()) as u32,
                    false,
                    FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
                    Some(&mut bytes_returned),
                    None,
                    None,
                )
            };
            if ok.is_err() || bytes_returned == 0 {
                break;
            }
            let mut should_ingest = false;
            let raw = unsafe {
                std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes_returned as usize)
            };
            let mut offset = 0usize;
            while offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= raw.len() {
                let info =
                    unsafe { &*(raw.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
                let name_bytes = info.FileNameLength as usize;
                let name_off = offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() - 2;
                if name_off + name_bytes <= raw.len() {
                    let utf16: Vec<u16> = raw[name_off..name_off + name_bytes]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&c| u16::from_le_bytes(c))
                        .collect();
                    let name = String::from_utf16_lossy(&utf16);
                    if !service.should_ignore_watch_event(&name) {
                        should_ingest = true;
                    }
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(info.NextEntryOffset as usize);
            }
            if should_ingest {
                std::thread::sleep(Duration::from_millis(500));
                let _ = service.ingest_directory(&saves_dir, codepage, None);
            }
        }
        unsafe {
            let _ = CloseHandle(handle);
        }
    });
}

#[cfg(not(windows))]
pub fn spawn_saves_directory_watcher(
    _service: std::sync::Arc<SaveAtlasService>,
    _saves_dir: PathBuf,
    _codepage: u32,
) {
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fos::{extract_fos_preview_png, parse_fos_header_bytes, read_fos_header_and_rgb24};

    fn make_fos(
        width: u32,
        height: u32,
        save_num: u32,
        player: &[u8],
        loc: &[u8],
        pixel_payload: &[u8],
    ) -> Vec<u8> {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&48u32.to_le_bytes());
        hdr.push(b'|');
        let mut lang = [0u8; 64];
        lang[..7].copy_from_slice(b"ENGLISH");
        hdr.extend_from_slice(&lang);
        hdr.push(b'|');
        hdr.extend_from_slice(&width.to_le_bytes());
        hdr.push(b'|');
        hdr.extend_from_slice(&height.to_le_bytes());
        hdr.push(b'|');
        hdr.extend_from_slice(&save_num.to_le_bytes());
        hdr.push(b'|');
        for field in [player, b"Courier".as_slice()] {
            hdr.extend_from_slice(&(field.len() as u16).to_le_bytes());
            hdr.push(b'|');
            hdr.extend_from_slice(field);
            hdr.push(b'|');
        }
        hdr.extend_from_slice(&10i32.to_le_bytes());
        hdr.push(b'|');
        for field in [loc, b"001.00.00".as_slice()] {
            hdr.extend_from_slice(&(field.len() as u16).to_le_bytes());
            hdr.push(b'|');
            hdr.extend_from_slice(field);
            hdr.push(b'|');
        }

        let mut file = Vec::new();
        file.extend_from_slice(b"FO3SAVEGAME");
        file.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
        file.extend_from_slice(&hdr);
        file.extend_from_slice(pixel_payload);
        file
    }

    #[test]
    fn f2_fuzz_malformed_fos_rejects_without_panic_or_oom() {
        let tmp = tempfile::tempdir().expect("tmp");
        let thumb_dir = tmp.path().join("thumbs");

        // 1. w = 50000, h = 50000 -> MUST reject immediately without OOM
        let huge_dim = make_fos(50_000, 50_000, 1, b"Courier", b"Goodsprings", &[0u8; 16]);
        let p1 = tmp.path().join("huge.fos");
        fs::write(&p1, &huge_dim).expect("w1");
        assert!(read_fos_header_and_rgb24(&p1, 1251).is_err());
        assert!(extract_fos_preview_png(&p1, &thumb_dir, 1251).is_err());

        // 2. declared_bytes (100 * 100 * 3 = 30000) > remaining_file_size (16) -> MUST reject
        let trunc_pix = make_fos(100, 100, 2, b"Courier", b"Novac", &[0u8; 16]);
        let p2 = tmp.path().join("trunc_pix.fos");
        fs::write(&p2, &trunc_pix).expect("w2");
        assert!(read_fos_header_and_rgb24(&p2, 1251).is_err());

        // 3. Truncated CP1251 string inside header -> MUST reject cleanly
        let mut trunc_hdr = make_fos(
            2,
            2,
            3,
            b"\xC3\xE8\xF4",
            b"\xCC\xEE\xF5\xE0\xE2\xE5",
            &[0u8; 12],
        );
        trunc_hdr.truncate(40);
        assert!(parse_fos_header_bytes(&trunc_hdr, 1251).is_err());

        // 4. Valid 4x3 RGB24 preview -> extracts valid PNG with magic header
        let valid = make_fos(
            4,
            3,
            4,
            b"\xC3\xE8\xF4",
            b"\xCC\xEE\xF5\xE0\xE2\xE5",
            &[0x55u8; 4 * 3 * 3],
        );
        let p4 = tmp.path().join("valid.fos");
        fs::write(&p4, &valid).expect("w4");
        let png_path = extract_fos_preview_png(&p4, &thumb_dir, 1251).expect("valid png");
        let png_bytes = fs::read(&png_path).expect("read png");
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn f2_rollback_refuses_live_overwrite_and_writes_nvse_before_fos_with_suppression() {
        let tmp = tempfile::tempdir().expect("tmp");
        let data_dir = tmp.path().join("data");
        let saves_dir = tmp.path().join("Saves");
        fs::create_dir_all(&saves_dir).expect("mkdir saves");

        let save1_bytes = make_fos(2, 2, 10, b"Courier", b"Goodsprings", &[1u8; 12]);
        fs::write(saves_dir.join("Save1.fos"), &save1_bytes).expect("write fos");
        fs::write(saves_dir.join("Save1.nvse"), b"NVSE-COSAVE-PAYLOAD").expect("write nvse");

        let svc = SaveAtlasService::new(data_dir);
        let snap = svc
            .ingest_directory(&saves_dir, 1251, None)
            .expect("ingest ok");
        assert_eq!(snap.nodes.len(), 1);
        assert!(snap.nodes[0].has_nvse_cosave);
        let node_id = snap.nodes[0].id.clone();

        // Attempt to restore with path traversal node_id (CRITICAL #3) -> MUST FAIL!
        assert!(svc
            .restore_branch("..\\..\\evil", "SafeSlot", &saves_dir)
            .is_err());
        assert!(svc
            .tag_branch(&saves_dir, "../bad", Some("НКР".to_string()))
            .is_err());

        // Attempt to restore into existing live `Save1.fos` -> MUST FAIL (replace_existing = false)
        assert!(svc.restore_branch(&node_id, "Save1", &saves_dir).is_err());
        assert_eq!(
            fs::read(saves_dir.join("Save1.fos")).expect("r"),
            save1_bytes
        );

        // Restore into brand-new slot `Save_Branch_01` -> .nvse written STRICTLY BEFORE .fos & both suppressed!
        let restored = svc
            .restore_branch(&node_id, "Save_Branch_01", &saves_dir)
            .expect("restore ok");
        assert_eq!(
            restored.write_order,
            vec![
                "Save_Branch_01.nvse".to_string(),
                "Save_Branch_01.fos".to_string()
            ]
        );
        assert!(saves_dir.join("Save_Branch_01.nvse").is_file());
        assert!(saves_dir.join("Save_Branch_01.fos").is_file());
        assert!(svc.is_suppressed("Save_Branch_01.nvse"));
        assert!(svc.is_suppressed("Save_Branch_01.fos"));
        assert!(svc.should_ignore_watch_event("Save_Branch_01.fos"));
        assert!(svc.should_ignore_watch_event("Save_Branch_01.nvse"));
    }

    #[test]
    fn f2_ring_evicts_55_backups_to_max_50_and_ignores_tmp() {
        let tmp = tempfile::tempdir().expect("tmp");
        let data_dir = tmp.path().join("data");
        let saves_dir = tmp.path().join("Saves");
        fs::create_dir_all(&saves_dir).expect("mkdir saves");

        let svc = SaveAtlasService::new(data_dir);
        assert!(svc.should_ignore_watch_event("Save1.fos.tmp"));
        assert!(svc.should_ignore_watch_event("Save1.fos.bak"));
        assert!(!svc.should_ignore_watch_event("Save1.fos"));

        // Write 55 distinct saves + 1 `.tmp` file (must be ignored!)
        fs::write(
            saves_dir.join("IgnoreMe.fos.tmp"),
            make_fos(2, 2, 999, b"Courier", b"Temp", &[0u8; 12]),
        )
        .expect("write tmp");

        for i in 1u32..=55u32 {
            let pix = vec![(i & 0xFF) as u8; 12];
            let data = make_fos(2, 2, i, b"Courier", format!("Loc_{i}").as_bytes(), &pix);
            fs::write(saves_dir.join(format!("Save_{i:03}.fos")), &data).expect("write fos");
        }

        let snap = svc
            .ingest_directory(&saves_dir, 1251, None)
            .expect("ingest 55");
        assert!(
            snap.backup_count <= DEFAULT_MAX_BACKUP_COUNT,
            "Expected <= 50 backups after ring eviction, got {}",
            snap.backup_count
        );
        assert!(snap.total_backup_bytes <= DEFAULT_MAX_BACKUP_BYTES);
        assert!(!snap.nodes.iter().any(|n| n.filename.ends_with(".tmp")));

        // Verify monotonic edges derived for same player
        assert!(snap
            .nodes
            .iter()
            .any(|n| n.edge_kind == SaveEdgeKind::HeaderMonotonic));

        // Tag branch
        let tagged = svc
            .tag_branch(&saves_dir, &snap.nodes[0].id, Some("НКР".to_string()))
            .expect("tag ok");
        assert_eq!(tagged.nodes[0].branch_tag.as_deref(), Some("НКР"));
    }
}
