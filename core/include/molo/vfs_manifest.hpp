#pragma once

#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

#include "molo/result.hpp"

namespace molo::vfs {

struct VfsLayer {
    std::string mount;  // "data" | "docs_ini" | "plugins_txt"
    std::wstring source_dir;
    int32_t priority = 100;
    std::string plugin_id;
};

struct NativePluginManifestEntry {
    std::string id;
    std::wstring dll_path;
    std::string expected_sha256;
    int32_t priority = 100;
    std::vector<std::string> capabilities;
    uint32_t tick_budget_us = 250;
    uint32_t ipc_rate_limit_per_sec = 20;
};

struct VfsManifest {
    std::string session_id;
    std::wstring game_data_dir;
    std::wstring docs_ini_dir;
    std::wstring plugins_txt_path;
    std::wstring saves_dir;
    std::wstring overwrite_dir;
    std::wstring vfs_dirs_root;
    std::wstring xnvse_shim_path;
    std::vector<VfsLayer> layers;
    std::vector<NativePluginManifestEntry> native_plugins;
};

Result<VfsManifest> ParseVfsManifestJson(std::string_view json_utf8);
Result<VfsManifest> LoadVfsManifestFile(const std::wstring& path);

}  // namespace molo::vfs
