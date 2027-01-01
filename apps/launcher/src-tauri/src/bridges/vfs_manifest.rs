use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::atomic_write_bytes;
use crate::error::MoLoError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledVfsLayer {
    pub mount: String,
    pub source_dir: String,
    pub priority: i32,
    pub plugin_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledNativePlugin {
    pub id: String,
    pub dll_path: String,
    pub expected_sha256: String,
    pub priority: i32,
    pub capabilities: Vec<String>,
    pub tick_budget_us: u32,
    pub ipc_rate_limit_per_sec: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledVfsManifest {
    pub session_id: String,
    pub game_data_dir: String,
    pub docs_ini_dir: String,
    pub plugins_txt_path: String,
    pub saves_dir: String,
    pub overwrite_dir: String,
    pub vfs_dirs_root: String,
    pub xnvse_shim_path: String,
    pub layers: Vec<CompiledVfsLayer>,
    pub native_plugins: Vec<CompiledNativePlugin>,
}

#[derive(Debug, Clone)]
pub struct VfsLayerInput {
    pub plugin_id: String,
    pub plugin_root: PathBuf,
    pub mount: String,
    pub source_rel: String,
    pub priority: i32,
}

#[derive(Debug, Clone)]
pub struct CompileVfsManifestParams<'a> {
    pub data_dir: &'a Path,
    pub profile_id: &'a str,
    pub session_id: &'a str,
    pub game_data_dir: &'a Path,
    pub docs_ini_dir: Option<&'a Path>,
    pub plugins_txt_path: Option<&'a Path>,
    pub saves_dir: Option<&'a Path>,
    pub xnvse_shim_path: Option<&'a Path>,
    pub extra_layers: &'a [VfsLayerInput],
    pub native_plugins: &'a [CompiledNativePlugin],
    pub extra_ini_overrides: &'a [(&'a str, &'a str, &'a str)],
}

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn normalize_rel_segment_for_shim_check(seg: &str) -> String {
    seg.trim_end_matches(['.', ' ']).to_ascii_lowercase()
}

/// Returns `true` if a relative path inside a `"data"` VFS layer attempts to override
/// the reserved virtual shim `Data\NVSE\Plugins\molo_xnvse_shim.dll` (normalizing slashes,
/// case, and trailing Windows dots/spaces!). Neighbor files like `my_mod.ini` are allowed.
pub fn is_reserved_xnvse_shim_rel_path(rel_path: &str) -> bool {
    let normalized = rel_path.replace('/', "\\");
    let parts: Vec<String> = normalized
        .split('\\')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(normalize_rel_segment_for_shim_check)
        .collect();
    let trimmed = if parts.first().is_some_and(|p| p == "data") {
        &parts[1..]
    } else {
        &parts[..]
    };
    trimmed.len() == 3
        && trimmed[0] == "nvse"
        && trimmed[1] == "plugins"
        && trimmed[2] == "molo_xnvse_shim.dll"
}

fn validate_relative_subpath(rel: &str) -> Result<PathBuf, MoLoError> {
    if rel.trim().is_empty() {
        return Err(MoLoError::Validation(
            "VFS layer source is empty".to_string(),
        ));
    }
    if rel.contains(':') {
        return Err(MoLoError::Validation(format!(
            "VFS layer source '{rel}' contains forbidden NTFS ADS ':'"
        )));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(MoLoError::Validation(format!(
            "VFS layer source '{rel}' must be relative to plugin root"
        )));
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains(':') {
                    return Err(MoLoError::Validation(format!(
                        "VFS layer segment '{s}' contains forbidden NTFS ADS ':'"
                    )));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MoLoError::Validation(format!(
                    "VFS layer source '{rel}' escapes plugin root"
                )));
            }
        }
    }
    Ok(clean)
}

fn walk_and_validate_layer_tree(
    plugin_root_canon: &Path,
    layer_root: &Path,
    cur_dir: &Path,
    mount: &str,
) -> Result<(), MoLoError> {
    let dir_meta = fs::symlink_metadata(cur_dir)?;
    if is_reparse_point(&dir_meta) {
        return Err(MoLoError::Validation(format!(
            "VFS layer directory '{}' is a forbidden reparse point / symlink",
            cur_dir.display()
        )));
    }
    let canon_dir = fs::canonicalize(cur_dir)?;
    if !canon_dir.starts_with(plugin_root_canon) {
        return Err(MoLoError::Validation(format!(
            "VFS layer path '{}' escapes plugin root '{}'",
            canon_dir.display(),
            plugin_root_canon.display()
        )));
    }

    for entry_res in fs::read_dir(cur_dir)? {
        let entry = entry_res?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if is_reparse_point(&meta) {
            return Err(MoLoError::Validation(format!(
                "VFS layer entry '{}' is a forbidden reparse point / symlink",
                path.display()
            )));
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if fname.contains(':') {
            return Err(MoLoError::Validation(format!(
                "VFS layer entry '{fname}' contains forbidden NTFS ADS ':'"
            )));
        }
        if meta.is_dir() {
            walk_and_validate_layer_tree(plugin_root_canon, layer_root, &path, mount)?;
        } else if mount == "data" {
            let rel = path
                .strip_prefix(layer_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            if is_reserved_xnvse_shim_rel_path(&rel) {
                return Err(MoLoError::Validation(format!(
                    "VFS layer attempts to override reserved virtual shim '{rel}'"
                )));
            }
        }
    }
    Ok(())
}

/// Validates a single plugin `[[vfs_layers]]` declaration strictly inside `plugin_root`.
pub fn validate_vfs_layer(input: &VfsLayerInput) -> Result<PathBuf, MoLoError> {
    if !matches!(input.mount.as_str(), "data" | "docs_ini" | "plugins_txt") {
        return Err(MoLoError::Validation(format!(
            "unsupported VFS layer mount '{}'",
            input.mount
        )));
    }
    let clean_rel = validate_relative_subpath(&input.source_rel)?;
    let root_meta = fs::symlink_metadata(&input.plugin_root)?;
    if is_reparse_point(&root_meta) {
        return Err(MoLoError::Validation(
            "plugin root cannot be a reparse point / symlink".to_string(),
        ));
    }
    let plugin_root_canon = fs::canonicalize(&input.plugin_root)?;
    let source_dir = input.plugin_root.join(&clean_rel);
    if !source_dir.is_dir() {
        return Err(MoLoError::Validation(format!(
            "VFS layer source directory '{}' does not exist",
            source_dir.display()
        )));
    }
    walk_and_validate_layer_tree(&plugin_root_canon, &source_dir, &source_dir, &input.mount)?;
    Ok(source_dir)
}

fn upsert_ini_key(content: &str, section: &str, key: &str, value: &str) -> String {
    let section_hdr = format!("[{section}]");
    let mut lines: Vec<String> = content.lines().map(ToString::to_string).collect();
    let mut in_section = false;
    let mut section_found = false;
    let mut section_insert_idx = lines.len();
    let mut updated = false;

    for (idx, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_section {
                section_insert_idx = idx;
                in_section = false;
            }
            if trimmed.eq_ignore_ascii_case(&section_hdr) {
                in_section = true;
                section_found = true;
                section_insert_idx = idx + 1;
            }
            continue;
        }
        if in_section {
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    *line = format!("{key}={value}");
                    updated = true;
                    break;
                }
            }
            section_insert_idx = idx + 1;
        }
    }

    if !updated {
        if section_found {
            lines.insert(section_insert_idx, format!("{key}={value}"));
        } else {
            if !lines.is_empty() && !lines.last().is_some_and(|l| l.is_empty()) {
                lines.push(String::new());
            }
            lines.push(section_hdr);
            lines.push(format!("{key}={value}"));
        }
    }

    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

/// Prepares the virtual profile `Fallout.ini` under `profiles\<profile_id>\vfs-ini\Fallout.ini`
/// with `bInvalidateOlderFiles=1` enabled, NEVER touching or un-setting `ReadOnly` on the physical file.
pub fn prepare_virtual_ini_preset(
    data_dir: &Path,
    profile_id: &str,
    physical_docs_ini_dir: Option<&Path>,
    extra_overrides: &[(&str, &str, &str)],
) -> Result<PathBuf, MoLoError> {
    let vfs_ini_dir = data_dir.join("profiles").join(profile_id).join("vfs-ini");
    fs::create_dir_all(&vfs_ini_dir)?;

    let seed = physical_docs_ini_dir
        .map(|d| d.join("Fallout.ini"))
        .filter(|p| p.is_file())
        .and_then(|p| fs::read(&p).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();

    let mut virtual_ini = upsert_ini_key(&seed, "Archive", "bInvalidateOlderFiles", "1");
    for (section, key, val) in extra_overrides {
        virtual_ini = upsert_ini_key(&virtual_ini, section, key, val);
    }

    atomic_write_bytes(
        &vfs_ini_dir.join("Fallout.ini"),
        virtual_ini.as_bytes(),
        true,
    )?;
    Ok(vfs_ini_dir)
}

/// Compiles `runtime\vfs-manifest-<session_id>.json` atomically (`sync_all` + `MOVEFILE_WRITE_THROUGH`).
pub fn compile_vfs_manifest(params: &CompileVfsManifestParams<'_>) -> Result<PathBuf, MoLoError> {
    let overwrite_dir = params
        .data_dir
        .join("profiles")
        .join(params.profile_id)
        .join("overwrite");
    let vfs_dirs_root = params.data_dir.join("runtime").join("vfs-dirs");
    fs::create_dir_all(&overwrite_dir)?;
    fs::create_dir_all(&vfs_dirs_root)?;

    let mut layers = Vec::new();

    // Built-in data-only preset: virtual Fallout.ini with bInvalidateOlderFiles=1 (never touches physical ReadOnly INI!)
    let vfs_ini_dir = prepare_virtual_ini_preset(
        params.data_dir,
        params.profile_id,
        params.docs_ini_dir,
        params.extra_ini_overrides,
    )?;
    layers.push(CompiledVfsLayer {
        mount: "docs_ini".to_string(),
        source_dir: vfs_ini_dir.to_string_lossy().to_string(),
        priority: 1000,
        plugin_id: "molo_ini_vfs_preset".to_string(),
    });

    for input in params.extra_layers {
        let validated_dir = validate_vfs_layer(input)?;
        layers.push(CompiledVfsLayer {
            mount: input.mount.clone(),
            source_dir: validated_dir.to_string_lossy().to_string(),
            priority: input.priority,
            plugin_id: input.plugin_id.clone(),
        });
    }

    layers.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
    });

    let manifest = CompiledVfsManifest {
        session_id: params.session_id.to_string(),
        game_data_dir: params.game_data_dir.to_string_lossy().to_string(),
        docs_ini_dir: params
            .docs_ini_dir
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        plugins_txt_path: params
            .plugins_txt_path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        saves_dir: params
            .saves_dir
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        overwrite_dir: overwrite_dir.to_string_lossy().to_string(),
        vfs_dirs_root: vfs_dirs_root.to_string_lossy().to_string(),
        xnvse_shim_path: params
            .xnvse_shim_path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        layers,
        native_plugins: params.native_plugins.to_vec(),
    };

    let manifest_path = params
        .data_dir
        .join("runtime")
        .join(format!("vfs-manifest-{}.json", params.session_id));
    let json = serde_json::to_string_pretty(&manifest)?;
    atomic_write_bytes(&manifest_path, json.as_bytes(), true)?;
    Ok(manifest_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_xnvse_shim_override_even_with_trailing_dots_spaces_or_case() {
        assert!(is_reserved_xnvse_shim_rel_path(
            "Data/NVSE/Plugins/MOLO_XNVSE_SHIM.DLL. "
        ));
        assert!(is_reserved_xnvse_shim_rel_path(
            r"NVSE\Plugins\molo_xnvse_shim.dll..."
        ));
        assert!(is_reserved_xnvse_shim_rel_path(
            r"nvse\plugins \molo_xnvse_shim.dll "
        ));

        let tmp = tempfile::tempdir().expect("tmp");
        let plugin_root = tmp.path().join("plugins").join("evil_mod");
        let shim_dir = plugin_root.join("assets").join("NVSE").join("Plugins");
        fs::create_dir_all(&shim_dir).expect("mkdir");
        fs::write(shim_dir.join("MOLO_XNVSE_SHIM.DLL"), b"evil").expect("write");

        let layer = VfsLayerInput {
            plugin_id: "evil_mod".to_string(),
            plugin_root,
            mount: "data".to_string(),
            source_rel: "assets".to_string(),
            priority: 100,
        };
        assert!(validate_vfs_layer(&layer).is_err());
    }

    #[test]
    fn allows_neighbor_ini_inside_nvse_plugins() {
        assert!(!is_reserved_xnvse_shim_rel_path(
            r"Data\NVSE\Plugins\my_mod.ini"
        ));

        let tmp = tempfile::tempdir().expect("tmp");
        let plugin_root = tmp.path().join("plugins").join("good_mod");
        let ini_dir = plugin_root.join("assets").join("NVSE").join("Plugins");
        fs::create_dir_all(&ini_dir).expect("mkdir");
        fs::write(ini_dir.join("my_mod.ini"), b"[Main]\nEnabled=1\n").expect("write");

        let layer = VfsLayerInput {
            plugin_id: "good_mod".to_string(),
            plugin_root,
            mount: "data".to_string(),
            source_rel: "assets".to_string(),
            priority: 100,
        };
        assert!(validate_vfs_layer(&layer).is_ok());
    }

    #[test]
    fn blocks_ntfs_ads_and_reparse_escape() {
        let tmp = tempfile::tempdir().expect("tmp");
        let plugin_root = tmp.path().join("plugins").join("ads_mod");
        fs::create_dir_all(plugin_root.join("assets")).expect("mkdir");

        // NTFS ADS ':' blocked
        let ads_layer = VfsLayerInput {
            plugin_id: "ads_mod".to_string(),
            plugin_root: plugin_root.clone(),
            mount: "data".to_string(),
            source_rel: "assets\\foo:bar".to_string(),
            priority: 100,
        };
        assert!(validate_vfs_layer(&ads_layer).is_err());

        // Path traversal '..' blocked
        let trav_layer = VfsLayerInput {
            plugin_id: "ads_mod".to_string(),
            plugin_root: plugin_root.clone(),
            mount: "data".to_string(),
            source_rel: "..\\escape".to_string(),
            priority: 100,
        };
        assert!(validate_vfs_layer(&trav_layer).is_err());

        // Windows directory junction escape blocked via FILE_ATTRIBUTE_REPARSE_POINT
        #[cfg(windows)]
        {
            let outside = tmp.path().join("outside_secret");
            fs::create_dir_all(&outside).expect("mkdir outside");
            let link_path = plugin_root.join("assets").join("junction_out");
            let status = std::process::Command::new("cmd.exe")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_path.to_string_lossy(),
                    &outside.to_string_lossy(),
                ])
                .output();
            if status.is_ok_and(|o| o.status.success()) {
                let rep_layer = VfsLayerInput {
                    plugin_id: "ads_mod".to_string(),
                    plugin_root,
                    mount: "data".to_string(),
                    source_rel: "assets".to_string(),
                    priority: 100,
                };
                assert!(validate_vfs_layer(&rep_layer).is_err());
            }
        }
    }

    #[test]
    fn enables_archive_invalidation_in_virtual_ini_without_touching_readonly_original() {
        let tmp = tempfile::tempdir().expect("tmp");
        let data_dir = tmp.path().join("molo_data");
        let game_data = tmp.path().join("GameDir").join("Data");
        let docs_ini = tmp
            .path()
            .join("Документы")
            .join("My Games")
            .join("FalloutNV");
        fs::create_dir_all(&game_data).expect("mkdir game");
        fs::create_dir_all(&docs_ini).expect("mkdir docs");

        let phys_ini = docs_ini.join("Fallout.ini");
        let orig_bytes =
            b"[Archive]\r\nbInvalidateOlderFiles=0\r\n[Display]\r\nfDefaultFOV=75.0000\r\n";
        fs::write(&phys_ini, orig_bytes).expect("write orig ini");
        let mut perms = fs::metadata(&phys_ini).expect("meta").permissions();
        perms.set_readonly(true);
        fs::set_permissions(&phys_ini, perms).expect("set readonly");

        let manifest_path = compile_vfs_manifest(&CompileVfsManifestParams {
            data_dir: &data_dir,
            profile_id: "prof-1",
            session_id: "sess-1",
            game_data_dir: &game_data,
            docs_ini_dir: Some(&docs_ini),
            plugins_txt_path: None,
            saves_dir: Some(&docs_ini.join("Saves")),
            xnvse_shim_path: None,
            extra_layers: &[],
            native_plugins: &[],
            extra_ini_overrides: &[("Display", "fDefaultFOV", "90.0000")],
        })
        .expect("compile_vfs_manifest");

        assert!(manifest_path.is_file());
        // Physical ReadOnly Fallout.ini MUST remain untouched and ReadOnly!
        assert!(fs::metadata(&phys_ini)
            .expect("meta2")
            .permissions()
            .readonly());
        assert_eq!(fs::read(&phys_ini).expect("read phys"), orig_bytes);

        // Virtual profile Fallout.ini MUST have bInvalidateOlderFiles=1 and fDefaultFOV=90.0000!
        let virt_ini = fs::read_to_string(
            data_dir
                .join("profiles")
                .join("prof-1")
                .join("vfs-ini")
                .join("Fallout.ini"),
        )
        .expect("read virtual ini");
        assert!(virt_ini.contains("bInvalidateOlderFiles=1"));
        assert!(virt_ini.contains("fDefaultFOV=90.0000"));

        // Cleanup ReadOnly attribute so tempdir deletes cleanly
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut perms2 = fs::metadata(&phys_ini).expect("meta3").permissions();
            perms2.set_readonly(false);
            let _ = fs::set_permissions(&phys_ini, perms2);
        }
    }

    #[test]
    fn f2_shim_protection_and_ads() {
        blocks_xnvse_shim_override_even_with_trailing_dots_spaces_or_case();
        allows_neighbor_ini_inside_nvse_plugins();
        blocks_ntfs_ads_and_reparse_escape();
        enables_archive_invalidation_in_virtual_ini_without_touching_readonly_original();
    }
}
