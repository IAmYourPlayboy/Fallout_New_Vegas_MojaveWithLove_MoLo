use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use molo_launcher_lib::bridges::plugins_manifest::{
    compute_file_sha256_hex, is_valid_plugin_id, load_plugin_manifest_file,
    parse_and_validate_manifest_str,
};

fn usage() {
    eprintln!(
        "MoLo Modder SDK CLI (molo-sdk)\n\
         Usage:\n\
           molo-sdk validate-manifest <path/to/molo-plugin.toml>\n\
           molo-sdk hash <path/to/plugin.dll>\n\
           molo-sdk new <plugin_id> <out_dir>"
    );
}

fn scaffold_plugin(plugin_id: &str, out_dir: &Path) -> Result<(), String> {
    if !is_valid_plugin_id(plugin_id) {
        return Err(format!(
            "Invalid plugin_id '{plugin_id}' (must match ^[a-z][a-z0-9_-]{{2,31}}$)"
        ));
    }
    let root = out_dir.join(plugin_id);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;

    let toml_content = format!(
        r#"id = "{plugin_id}"
version = "0.1.0"
api_version = 1
min_core_version = "0.4.0"
tier = "native-x86"
entry = "bin/x86/{plugin_id}.dll"
priority = 100
supported_editions = ["SteamPCR", "SteamWW", "GOG", "Epic"]
dependencies = []
conflicts = []
requires_capabilities = []
capabilities = ["log", "ipc", "pattern_scan", "hooks_mid"]
tick_budget_us = 250
ipc_rate_limit_per_sec = 20
"#
    );
    fs::write(root.join("molo-plugin.toml"), toml_content).map_err(|e| e.to_string())?;

    let cpp_content = format!(
        r#"#include "molo/molo_plugin_v1.h"
#include "molo/molo_sdk.hpp"

class StarterPlugin {{
public:
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {{
        out.id = molo::sdk::ToStrView("{plugin_id}");
        out.version = molo::sdk::ToStrView("0.1.0");
        return true;
    }}

    int32_t Init(const MoLoHostApiV1& api, const MoLoHostInfoV1&) {{
        molo::sdk::SafeLog(&api, "info", "{plugin_id} initialized");
        return MOLO_ERR_OK;
    }}

    void Shutdown() {{}}
}};

MOLO_DEFINE_PLUGIN(StarterPlugin)
"#
    );
    fs::write(root.join("plugin.cpp"), cpp_content).map_err(|e| e.to_string())?;

    let cmake_content = format!(
        r#"cmake_minimum_required(VERSION 3.24)
project({plugin_id} LANGUAGES CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library({plugin_id} SHARED plugin.cpp)
target_include_directories({plugin_id} PRIVATE "${{MOLO_SDK_INCLUDE_DIR}}")
if(MSVC)
    target_compile_options({plugin_id} PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()
"#
    );
    fs::write(root.join("CMakeLists.txt"), cmake_content).map_err(|e| e.to_string())?;
    println!("Scaffolded MoLo SDK plugin at {}", root.display());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
        return ExitCode::from(2);
    }

    match args[1].as_str() {
        "validate-manifest" => {
            if args.len() != 3 && args.len() != 4 {
                usage();
                return ExitCode::from(2);
            }
            let path = PathBuf::from(&args[2]);
            let check_files = args.get(3).is_some_and(|a| a == "--check-files");
            let res = if check_files {
                load_plugin_manifest_file(&path)
            } else {
                fs::read_to_string(&path)
                    .map_err(molo_launcher_lib::error::MoLoError::from)
                    .and_then(|raw| parse_and_validate_manifest_str(&raw, None))
            };
            match res {
                Ok(m) => {
                    println!(
                        "OK: id={} version={} tier={} api_version={} priority={} caps={}",
                        m.id,
                        m.version,
                        m.tier,
                        m.api_version,
                        m.priority,
                        m.capabilities.join(",")
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("INVALID MANIFEST: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "hash" => {
            if args.len() != 3 {
                usage();
                return ExitCode::from(2);
            }
            let path = PathBuf::from(&args[2]);
            match compute_file_sha256_hex(&path) {
                Ok(hex) => {
                    println!("{hex}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("HASH ERROR: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "new" => {
            if args.len() != 4 {
                usage();
                return ExitCode::from(2);
            }
            let out_dir = PathBuf::from(&args[3]);
            match scaffold_plugin(&args[2], &out_dir) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("SCAFFOLD ERROR: {e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            usage();
            ExitCode::from(2)
        }
    }
}
