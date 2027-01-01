use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bridges::vfs_manifest::{validate_vfs_layer, CompiledNativePlugin, VfsLayerInput};
use crate::config::atomic_write_string;
use crate::error::MoLoError;

pub const PLUGIN_API_VERSION_V1: u32 = 1;
pub const MAX_TICK_BUDGET_US: u32 = 1000;
pub const MAX_IPC_RATE_LIMIT_PER_SEC: u32 = 60;

pub const ALLOWED_CAPABILITIES: &[&str] = &[
    "log",
    "ipc",
    "pattern_scan",
    "hooks_mid",
    "hooks_inline_unsafe",
    "main_loop_tick",
    "bridge_query",
    "xnvse_bridge",
];

fn default_priority() -> i32 {
    100
}

fn default_tick_budget_us() -> u32 {
    250
}

fn default_ipc_rate_limit_per_sec() -> u32 {
    20
}

fn default_editions() -> Vec<String> {
    vec![
        "SteamPCR".to_string(),
        "SteamWW".to_string(),
        "GOG".to_string(),
        "Epic".to_string(),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfsLayerManifest {
    pub mount: String,
    pub source: String,
    #[serde(default = "default_priority")]
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifestV1 {
    pub id: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub min_core_version: String,
    pub tier: String,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default = "default_editions")]
    pub supported_editions: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub requires_capabilities: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "default_tick_budget_us")]
    pub tick_budget_us: u32,
    #[serde(default = "default_ipc_rate_limit_per_sec")]
    pub ipc_rate_limit_per_sec: u32,
    #[serde(default)]
    pub vfs_layers: Vec<VfsLayerManifest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PluginTrustStore {
    /// Approved `(plugin_id -> lowercase hex sha256)` pairs.
    #[serde(default)]
    pub trusted_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrustStatus {
    DataOnly,
    Trusted,
    Untrusted,
    NeedsRetrust,
    BlockedMismatch,
    MissingEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSdkPlugin {
    pub id: String,
    pub version: String,
    pub tier: String,
    pub priority: i32,
    pub plugin_dir: String,
    pub entry_dll_path: Option<String>,
    pub current_sha256: Option<String>,
    pub trusted_sha256: Option<String>,
    pub trust_status: PluginTrustStatus,
    pub capabilities: Vec<String>,
    pub vfs_layers_count: usize,
    pub tick_budget_us: u32,
    pub ipc_rate_limit_per_sec: u32,
}

#[derive(Debug, Clone)]
pub struct ResolvedLaunchPlugins {
    pub vfs_layers: Vec<VfsLayerInput>,
    pub native_plugins: Vec<CompiledNativePlugin>,
}

/// Validates plugin ID against `^[a-z][a-z0-9_-]{2,31}$`.
pub fn is_valid_plugin_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if !(3..=32).contains(&bytes.len()) {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

pub fn compute_file_sha256_hex(path: &Path) -> Result<String, MoLoError> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn validate_relative_entry_path(rel: &str) -> Result<PathBuf, MoLoError> {
    if rel.trim().is_empty() || rel.contains(':') {
        return Err(MoLoError::Validation(format!(
            "Invalid native plugin entry path '{rel}'"
        )));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(MoLoError::Validation(format!(
            "Native plugin entry '{rel}' must be relative to plugin directory"
        )));
    }
    let mut clean = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MoLoError::Validation(format!(
                    "Native plugin entry '{rel}' escapes plugin directory"
                )));
            }
        }
    }
    if !clean
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
    {
        return Err(MoLoError::Validation(format!(
            "Native plugin entry '{rel}' must point to a .dll binary"
        )));
    }
    Ok(clean)
}

pub fn parse_and_validate_manifest_str(
    toml_raw: &str,
    plugin_root: Option<&Path>,
) -> Result<PluginManifestV1, MoLoError> {
    let mut manifest: PluginManifestV1 = toml::from_str(toml_raw)
        .map_err(|e| MoLoError::Validation(format!("Invalid molo-plugin.toml: {e}")))?;

    if !is_valid_plugin_id(&manifest.id) {
        return Err(MoLoError::Validation(format!(
            "Invalid plugin id '{}' (must match ^[a-z][a-z0-9_-]{{2,31}}$)",
            manifest.id
        )));
    }
    if manifest.version.trim().is_empty() {
        return Err(MoLoError::Validation(
            "Plugin version must not be empty".to_string(),
        ));
    }
    if manifest.api_version != PLUGIN_API_VERSION_V1 {
        return Err(MoLoError::Validation(format!(
            "Unsupported plugin api_version {} (expected {})",
            manifest.api_version, PLUGIN_API_VERSION_V1
        )));
    }
    if manifest.tier != "data-only" && manifest.tier != "native-x86" {
        return Err(MoLoError::Validation(format!(
            "Unsupported plugin tier '{}' (expected 'data-only' or 'native-x86')",
            manifest.tier
        )));
    }

    if manifest.tier == "native-x86" {
        let entry_rel = manifest.entry.as_deref().ok_or_else(|| {
            MoLoError::Validation(format!(
                "Plugin '{}' with tier='native-x86' must specify 'entry'",
                manifest.id
            ))
        })?;
        let clean_entry = validate_relative_entry_path(entry_rel)?;
        if let Some(root) = plugin_root {
            let full = root.join(&clean_entry);
            if !full.is_file() {
                return Err(MoLoError::Validation(format!(
                    "Plugin '{}' entry DLL '{}' not found",
                    manifest.id,
                    full.display()
                )));
            }
        }
    }

    for cap in &manifest.capabilities {
        if !ALLOWED_CAPABILITIES.contains(&cap.as_str()) {
            return Err(MoLoError::Validation(format!(
                "Plugin '{}' requests unknown capability '{cap}'",
                manifest.id
            )));
        }
    }

    for dep in &manifest.dependencies {
        if !is_valid_plugin_id(dep) {
            return Err(MoLoError::Validation(format!(
                "Plugin '{}' has invalid dependency id '{dep}'",
                manifest.id
            )));
        }
        if dep == &manifest.id {
            return Err(MoLoError::Validation(format!(
                "Plugin '{}' cannot depend on itself",
                manifest.id
            )));
        }
    }

    // Host-side mandatory clamping
    manifest.tick_budget_us = manifest.tick_budget_us.clamp(1, MAX_TICK_BUDGET_US);
    manifest.ipc_rate_limit_per_sec = manifest
        .ipc_rate_limit_per_sec
        .clamp(1, MAX_IPC_RATE_LIMIT_PER_SEC);

    for layer in &manifest.vfs_layers {
        if !matches!(layer.mount.as_str(), "data" | "docs_ini" | "plugins_txt") {
            return Err(MoLoError::Validation(format!(
                "Plugin '{}' has unsupported VFS mount '{}'",
                manifest.id, layer.mount
            )));
        }
        if layer.source.contains(':') || Path::new(&layer.source).is_absolute() {
            return Err(MoLoError::Validation(format!(
                "Plugin '{}' has unsafe VFS source '{}'",
                manifest.id, layer.source
            )));
        }
        if let Some(root) = plugin_root {
            let input = VfsLayerInput {
                plugin_id: manifest.id.clone(),
                plugin_root: root.to_path_buf(),
                mount: layer.mount.clone(),
                source_rel: layer.source.clone(),
                priority: layer.priority,
            };
            validate_vfs_layer(&input)?;
        }
    }

    Ok(manifest)
}

pub fn load_plugin_manifest_file(manifest_path: &Path) -> Result<PluginManifestV1, MoLoError> {
    let raw = fs::read_to_string(manifest_path)?;
    let root = manifest_path.parent();
    parse_and_validate_manifest_str(&raw, root)
}

/// Validates dependency presence, conflicts, acyclicity, and returns manifests sorted
/// deterministically by `(priority, id)`.
pub fn validate_and_sort_manifests(
    manifests: &[PluginManifestV1],
) -> Result<Vec<PluginManifestV1>, MoLoError> {
    let mut by_id: BTreeMap<&str, &PluginManifestV1> = BTreeMap::new();
    for m in manifests {
        if by_id.insert(m.id.as_str(), m).is_some() {
            return Err(MoLoError::Validation(format!(
                "Duplicate plugin id '{}'",
                m.id
            )));
        }
    }

    // Check missing dependencies and conflicts
    for m in manifests {
        for dep in &m.dependencies {
            if !by_id.contains_key(dep.as_str()) {
                return Err(MoLoError::Validation(format!(
                    "Plugin '{}' requires missing dependency '{}'",
                    m.id, dep
                )));
            }
        }
        for conf in &m.conflicts {
            if by_id.contains_key(conf.as_str()) {
                return Err(MoLoError::Validation(format!(
                    "Plugin '{}' conflicts with active plugin '{}'",
                    m.id, conf
                )));
            }
        }
    }

    // Detect dependency cycles via 3-color DFS (0=unvisited, 1=visiting, 2=visited)
    let mut color: BTreeMap<&str, u8> = BTreeMap::new();
    fn dfs<'a>(
        node: &'a str,
        by_id: &BTreeMap<&'a str, &'a PluginManifestV1>,
        color: &mut BTreeMap<&'a str, u8>,
    ) -> Result<(), MoLoError> {
        color.insert(node, 1);
        if let Some(m) = by_id.get(node) {
            for dep in &m.dependencies {
                match color.get(dep.as_str()).copied().unwrap_or(0) {
                    1 => {
                        return Err(MoLoError::Validation(format!(
                            "Dependency cycle detected involving '{node}' -> '{dep}'"
                        )));
                    }
                    0 => dfs(dep.as_str(), by_id, color)?,
                    _ => {}
                }
            }
        }
        color.insert(node, 2);
        Ok(())
    }

    let ids: Vec<&str> = by_id.keys().copied().collect();
    for id in ids {
        if color.get(id).copied().unwrap_or(0) == 0 {
            dfs(id, &by_id, &mut color)?;
        }
    }

    let mut sorted = manifests.to_vec();
    sorted.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    Ok(sorted)
}

pub fn trust_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("trusted-plugins.json")
}

pub fn load_trust_store(data_dir: &Path) -> Result<PluginTrustStore, MoLoError> {
    let path = trust_store_path(data_dir);
    if !path.is_file() {
        return Ok(PluginTrustStore::default());
    }
    let raw = fs::read_to_string(&path)?;
    let store: PluginTrustStore = serde_json::from_str(&raw)?;
    Ok(store)
}

pub fn save_trust_store(data_dir: &Path, store: &PluginTrustStore) -> Result<(), MoLoError> {
    let json = serde_json::to_string_pretty(store)?;
    atomic_write_string(&trust_store_path(data_dir), &json)
}

pub fn evaluate_trust(
    manifest: &PluginManifestV1,
    current_sha256: Option<&str>,
    trust_store: &PluginTrustStore,
    dev_mode: bool,
) -> PluginTrustStatus {
    if manifest.tier == "data-only" {
        return PluginTrustStatus::DataOnly;
    }
    let Some(cur) = current_sha256 else {
        return PluginTrustStatus::MissingEntry;
    };
    match trust_store.trusted_sha256.get(&manifest.id) {
        Some(pinned) if pinned.eq_ignore_ascii_case(cur) => PluginTrustStatus::Trusted,
        Some(_) => {
            if dev_mode {
                PluginTrustStatus::NeedsRetrust
            } else {
                PluginTrustStatus::BlockedMismatch
            }
        }
        None => {
            if dev_mode {
                PluginTrustStatus::NeedsRetrust
            } else {
                PluginTrustStatus::Untrusted
            }
        }
    }
}

pub fn trust_plugin_sha256(
    data_dir: &Path,
    plugin_id: &str,
    sha256_hex: &str,
) -> Result<PluginTrustStore, MoLoError> {
    if !is_valid_plugin_id(plugin_id) {
        return Err(MoLoError::Validation(format!(
            "Invalid plugin id '{plugin_id}'"
        )));
    }
    let lower = sha256_hex.trim().to_ascii_lowercase();
    if lower.len() != 64 || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(MoLoError::Validation(
            "SHA-256 hash must be exactly 64 hex characters".to_string(),
        ));
    }
    let mut store = load_trust_store(data_dir)?;
    store.trusted_sha256.insert(plugin_id.to_string(), lower);
    save_trust_store(data_dir, &store)?;
    Ok(store)
}

pub fn plugins_root_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

pub fn discover_sdk_plugins(
    data_dir: &Path,
    dev_mode: bool,
) -> Result<Vec<DiscoveredSdkPlugin>, MoLoError> {
    let root = plugins_root_dir(data_dir);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let store = load_trust_store(data_dir)?;
    let mut found = Vec::new();

    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("molo-plugin.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let Ok(manifest) = load_plugin_manifest_file(&manifest_path) else {
            continue;
        };
        let entry_dll = manifest
            .entry
            .as_deref()
            .and_then(|rel| validate_relative_entry_path(rel).ok())
            .map(|rel| dir.join(rel));
        let current_sha = entry_dll
            .as_deref()
            .filter(|p| p.is_file())
            .and_then(|p| compute_file_sha256_hex(p).ok());
        let trust_status = evaluate_trust(&manifest, current_sha.as_deref(), &store, dev_mode);
        let trusted_sha256 = store.trusted_sha256.get(&manifest.id).cloned();

        found.push(DiscoveredSdkPlugin {
            id: manifest.id,
            version: manifest.version,
            tier: manifest.tier,
            priority: manifest.priority,
            plugin_dir: dir.to_string_lossy().to_string(),
            entry_dll_path: entry_dll.map(|p| p.to_string_lossy().to_string()),
            current_sha256: current_sha,
            trusted_sha256,
            trust_status,
            capabilities: manifest.capabilities,
            vfs_layers_count: manifest.vfs_layers.len(),
            tick_budget_us: manifest.tick_budget_us,
            ipc_rate_limit_per_sec: manifest.ipc_rate_limit_per_sec,
        });
    }

    found.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    Ok(found)
}

/// Resolves enabled SDK plugins for a profile launch, enforcing dependencies, conflicts,
/// SHA-256 trust pinning, and creating writable `profiles\<profile_id>\plugin-data\<plugin_id>\`.
pub fn resolve_launch_plugins(
    data_dir: &Path,
    profile_id: &str,
    enabled_modules: &BTreeMap<String, bool>,
    edition: &str,
    dev_mode: bool,
) -> Result<ResolvedLaunchPlugins, MoLoError> {
    let root = plugins_root_dir(data_dir);
    if !root.is_dir() {
        return Ok(ResolvedLaunchPlugins {
            vfs_layers: Vec::new(),
            native_plugins: Vec::new(),
        });
    }
    let store = load_trust_store(data_dir)?;
    let mut active_manifests: Vec<(PathBuf, PluginManifestV1)> = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("molo-plugin.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let folder_id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        // IMPORTANT #10 fix: broken manifest for a disabled plugin MUST NOT block launching the game!
        let manifest = match load_plugin_manifest_file(&manifest_path) {
            Ok(m) => m,
            Err(err) => {
                if enabled_modules.get(&folder_id).copied().unwrap_or(false) {
                    return Err(err);
                }
                continue;
            }
        };
        // Plugins are enabled only when explicitly enabled (or not disabled) — native-x86 defaults to opt-in unless trusted & enabled
        let enabled = enabled_modules
            .get(&manifest.id)
            .copied()
            .unwrap_or(manifest.tier == "data-only");
        if !enabled {
            continue;
        }
        if !manifest.supported_editions.is_empty()
            && !manifest
                .supported_editions
                .iter()
                .any(|e| e.eq_ignore_ascii_case(edition))
        {
            continue;
        }
        if seen_ids.insert(manifest.id.clone()) {
            active_manifests.push((dir, manifest));
        }
    }

    let only_manifests: Vec<PluginManifestV1> =
        active_manifests.iter().map(|(_, m)| m.clone()).collect();
    let sorted = validate_and_sort_manifests(&only_manifests)?;
    let dir_by_id: BTreeMap<String, PathBuf> = active_manifests
        .into_iter()
        .map(|(d, m)| (m.id, d))
        .collect();

    let mut vfs_layers = Vec::new();
    let mut native_plugins = Vec::new();

    for manifest in sorted {
        let Some(plugin_dir) = dir_by_id.get(&manifest.id) else {
            continue;
        };
        for layer in &manifest.vfs_layers {
            vfs_layers.push(VfsLayerInput {
                plugin_id: manifest.id.clone(),
                plugin_root: plugin_dir.clone(),
                mount: layer.mount.clone(),
                source_rel: layer.source.clone(),
                priority: layer.priority,
            });
        }
        if manifest.tier == "native-x86" {
            let entry_rel = manifest.entry.as_deref().ok_or_else(|| {
                MoLoError::Validation(format!("Missing entry for native plugin '{}'", manifest.id))
            })?;
            let dll_path = plugin_dir.join(validate_relative_entry_path(entry_rel)?);
            let cur_sha = compute_file_sha256_hex(&dll_path)?;
            let trust = evaluate_trust(&manifest, Some(&cur_sha), &store, dev_mode);
            if trust != PluginTrustStatus::Trusted {
                return Err(MoLoError::Validation(format!(
                    "Native plugin '{}' is not trusted (status: {:?}). Approve SHA-256 {} before launch.",
                    manifest.id, trust, cur_sha
                )));
            }
            // Pre-create writable per-profile plugin data directory (never inside <GameDir>!)
            let plugin_data_dir = data_dir
                .join("profiles")
                .join(profile_id)
                .join("plugin-data")
                .join(&manifest.id);
            fs::create_dir_all(&plugin_data_dir)?;

            native_plugins.push(CompiledNativePlugin {
                id: manifest.id,
                dll_path: dll_path.to_string_lossy().to_string(),
                expected_sha256: cur_sha,
                priority: manifest.priority,
                capabilities: manifest.capabilities,
                tick_budget_us: manifest.tick_budget_us,
                ipc_rate_limit_per_sec: manifest.ipc_rate_limit_per_sec,
            });
        }
    }

    Ok(ResolvedLaunchPlugins {
        vfs_layers,
        native_plugins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(id: &str, priority: i32, deps: &[&str]) -> PluginManifestV1 {
        PluginManifestV1 {
            id: id.to_string(),
            version: "1.0.0".to_string(),
            api_version: 1,
            min_core_version: "0.4.0".to_string(),
            tier: "data-only".to_string(),
            entry: None,
            priority,
            supported_editions: default_editions(),
            dependencies: deps.iter().map(|s| s.to_string()).collect(),
            conflicts: Vec::new(),
            requires_capabilities: Vec::new(),
            capabilities: vec!["log".to_string()],
            tick_budget_us: 250,
            ipc_rate_limit_per_sec: 20,
            vfs_layers: Vec::new(),
        }
    }

    #[test]
    fn rejects_dependency_cycles_and_missing_deps() {
        let a = sample_manifest("mod_alpha", 10, &["mod_beta"]);
        let b = sample_manifest("mod_beta", 20, &["mod_alpha"]);
        let err = validate_and_sort_manifests(&[a, b]).expect_err("cycle must fail");
        assert!(err.to_string().contains("cycle"));

        let lonely = sample_manifest("mod_gamma", 10, &["missing_dep"]);
        let err2 = validate_and_sort_manifests(&[lonely]).expect_err("missing dep must fail");
        assert!(err2.to_string().contains("missing dependency"));
    }

    #[test]
    fn rejects_invalid_id_api_version_and_missing_native_entry() {
        let bad_id = r#"
id = "Bad_ID"
version = "1.0.0"
api_version = 1
tier = "data-only"
"#;
        assert!(parse_and_validate_manifest_str(bad_id, None).is_err());

        let bad_api = r#"
id = "valid_mod"
version = "1.0.0"
api_version = 2
tier = "data-only"
"#;
        assert!(parse_and_validate_manifest_str(bad_api, None).is_err());

        let missing_entry = r#"
id = "native_mod"
version = "1.0.0"
api_version = 1
tier = "native-x86"
"#;
        assert!(parse_and_validate_manifest_str(missing_entry, None).is_err());
    }

    #[test]
    fn clamps_budgets_and_sorts_deterministically_by_priority_then_id() {
        let raw = r#"
id = "heavy_mod"
version = "1.0.0"
api_version = 1
tier = "data-only"
tick_budget_us = 9999
ipc_rate_limit_per_sec = 999
"#;
        let parsed = parse_and_validate_manifest_str(raw, None).expect("parse valid");
        assert_eq!(parsed.tick_budget_us, 1000);
        assert_eq!(parsed.ipc_rate_limit_per_sec, 60);

        let m1 = sample_manifest("mod_zeta", 50, &[]);
        let m2 = sample_manifest("mod_alpha", 50, &[]);
        let m3 = sample_manifest("mod_first", 10, &[]);
        let sorted = validate_and_sort_manifests(&[m1, m2, m3]).expect("sort ok");
        let ids: Vec<&str> = sorted.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["mod_first", "mod_alpha", "mod_zeta"]);
    }

    #[test]
    fn trust_store_blocks_modified_dll_when_dev_mode_off_and_flags_needs_retrust_when_on() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path();
        let plugin_dir = data_dir.join("plugins").join("sample_native");
        fs::create_dir_all(plugin_dir.join("bin")).expect("mkdir");
        let dll_path = plugin_dir.join("bin").join("sample.dll");
        fs::write(&dll_path, b"MZ-original-dll-bytes").expect("write dll");
        let orig_sha = compute_file_sha256_hex(&dll_path).expect("sha");

        let manifest_toml = r#"
id = "sample_native"
version = "1.0.0"
api_version = 1
tier = "native-x86"
entry = "bin/sample.dll"
capabilities = ["log", "ipc"]
"#;
        fs::write(plugin_dir.join("molo-plugin.toml"), manifest_toml).expect("write toml");

        // Trust original bytes
        trust_plugin_sha256(data_dir, "sample_native", &orig_sha).expect("trust");
        let list_ok = discover_sdk_plugins(data_dir, false).expect("discover");
        assert_eq!(list_ok.len(), 1);
        assert_eq!(list_ok[0].trust_status, PluginTrustStatus::Trusted);

        // Mutate DLL bytes on disk without re-trusting!
        fs::write(&dll_path, b"MZ-rebuilt-modified-bytes").expect("tamper dll");

        // dev_mode = false -> BlockedMismatch
        let list_prod = discover_sdk_plugins(data_dir, false).expect("discover prod");
        assert_eq!(
            list_prod[0].trust_status,
            PluginTrustStatus::BlockedMismatch
        );

        // dev_mode = true -> NeedsRetrust
        let list_dev = discover_sdk_plugins(data_dir, true).expect("discover dev");
        assert_eq!(list_dev[0].trust_status, PluginTrustStatus::NeedsRetrust);

        // Launch resolution must refuse tampered DLL in BOTH modes until explicitly re-trusted!
        let mut enabled = BTreeMap::new();
        enabled.insert("sample_native".to_string(), true);
        assert!(resolve_launch_plugins(data_dir, "prof1", &enabled, "SteamPCR", false).is_err());
        assert!(resolve_launch_plugins(data_dir, "prof1", &enabled, "SteamPCR", true).is_err());

        // 1-click re-trust unblocks launch and creates per-profile plugin-data dir
        let new_sha = compute_file_sha256_hex(&dll_path).expect("new sha");
        trust_plugin_sha256(data_dir, "sample_native", &new_sha).expect("retrust");
        let resolved =
            resolve_launch_plugins(data_dir, "prof1", &enabled, "SteamPCR", true).expect("launch");
        assert_eq!(resolved.native_plugins.len(), 1);
        assert_eq!(resolved.native_plugins[0].expected_sha256, new_sha);
        assert!(data_dir
            .join("profiles")
            .join("prof1")
            .join("plugin-data")
            .join("sample_native")
            .is_dir());

        // IMPORTANT #10 regression: broken disabled plugin folder MUST NOT block launch!
        let broken_dir = data_dir.join("plugins").join("broken_disabled_mod");
        fs::create_dir_all(&broken_dir).expect("mkdir broken");
        fs::write(broken_dir.join("molo-plugin.toml"), "id = \"BAD_ID\"\n").expect("write broken");
        let resolved2 = resolve_launch_plugins(data_dir, "prof1", &enabled, "SteamPCR", true)
            .expect("skip broken disabled");
        assert_eq!(resolved2.native_plugins.len(), 1);
    }
}
