#include "molo/vfs_manifest.hpp"

#include <algorithm>
#include <filesystem>
#include <fstream>
#include <sstream>

#include "molo/ipc_framing.hpp"
#include "molo/win32_raii.hpp"

namespace molo::vfs {

namespace {

std::wstring ReadOptWString(const nlohmann::json& obj, const char* key) {
    const auto it = obj.find(key);
    if (it == obj.end() || !it->is_string()) {
        return {};
    }
    return Utf8ToWide(it->get<std::string>());
}

}  // namespace

Result<VfsManifest> ParseVfsManifestJson(std::string_view json_utf8) {
    const auto parsed = ipc::SafeParseJson(json_utf8);
    if (!parsed.has_value() || !parsed->is_object()) {
        return Result<VfsManifest>::Failure("invalid VFS manifest JSON");
    }
    const nlohmann::json& doc = *parsed;

    VfsManifest m;
    m.session_id = doc.value("session_id", "");
    m.game_data_dir = ReadOptWString(doc, "game_data_dir");
    m.docs_ini_dir = ReadOptWString(doc, "docs_ini_dir");
    m.plugins_txt_path = ReadOptWString(doc, "plugins_txt_path");
    m.saves_dir = ReadOptWString(doc, "saves_dir");
    m.overwrite_dir = ReadOptWString(doc, "overwrite_dir");
    m.vfs_dirs_root = ReadOptWString(doc, "vfs_dirs_root");
    m.xnvse_shim_path = ReadOptWString(doc, "xnvse_shim_path");

    if (m.game_data_dir.empty() || m.overwrite_dir.empty()) {
        return Result<VfsManifest>::Failure("VFS manifest missing required game_data_dir or overwrite_dir");
    }

    if (const auto layers_it = doc.find("layers"); layers_it != doc.end() && layers_it->is_array()) {
        for (const auto& item : *layers_it) {
            if (!item.is_object()) {
                continue;
            }
            VfsLayer layer;
            layer.mount = item.value("mount", "");
            layer.source_dir = ReadOptWString(item, "source_dir");
            layer.priority = item.value("priority", 100);
            layer.plugin_id = item.value("plugin_id", "");
            if (!layer.mount.empty() && !layer.source_dir.empty()) {
                m.layers.push_back(std::move(layer));
            }
        }
    }

    // Deterministic order: higher priority layers sorted by (priority, plugin_id)
    std::stable_sort(m.layers.begin(), m.layers.end(), [](const VfsLayer& a, const VfsLayer& b) {
        if (a.priority != b.priority) {
            return a.priority < b.priority;
        }
        return a.plugin_id < b.plugin_id;
    });

    if (const auto plugins_it = doc.find("native_plugins");
        plugins_it != doc.end() && plugins_it->is_array()) {
        for (const auto& item : *plugins_it) {
            if (!item.is_object()) {
                continue;
            }
            NativePluginManifestEntry entry;
            entry.id = item.value("id", "");
            entry.dll_path = ReadOptWString(item, "dll_path");
            entry.expected_sha256 = item.value("expected_sha256", "");
            entry.priority = item.value("priority", 100);
            entry.tick_budget_us = item.value("tick_budget_us", 250U);
            entry.ipc_rate_limit_per_sec = item.value("ipc_rate_limit_per_sec", 20U);
            if (const auto caps_it = item.find("capabilities");
                caps_it != item.end() && caps_it->is_array()) {
                for (const auto& c : *caps_it) {
                    if (c.is_string()) {
                        entry.capabilities.push_back(c.get<std::string>());
                    }
                }
            }
            if (!entry.id.empty() && !entry.dll_path.empty()) {
                m.native_plugins.push_back(std::move(entry));
            }
        }
    }

    return Result<VfsManifest>::Success(std::move(m));
}

Result<VfsManifest> LoadVfsManifestFile(const std::wstring& path) {
    if (path.empty()) {
        return Result<VfsManifest>::Failure("empty VFS manifest path");
    }
    std::ifstream file(std::filesystem::path(path), std::ios::binary);
    if (!file) {
        return Result<VfsManifest>::Failure("failed to open VFS manifest file");
    }
    std::ostringstream ss;
    ss << file.rdbuf();
    return ParseVfsManifestJson(ss.str());
}

}  // namespace molo::vfs
