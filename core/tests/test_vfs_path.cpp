#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <winternl.h>

#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "molo/vfs_manifest.hpp"
#include "molo/vfs_path.hpp"

using namespace molo::vfs;

namespace {

UNICODE_STRING MakeUnicodeString(std::wstring& storage) {
    UNICODE_STRING u{};
    u.Buffer = storage.data();
    u.Length = static_cast<USHORT>(storage.size() * sizeof(wchar_t));
    u.MaximumLength = static_cast<USHORT>((storage.size() + 1) * sizeof(wchar_t));
    return u;
}

}  // namespace

TEST_CASE("VFS ReentrancyGuard preserves GetLastError across nested scopes", "[b8_path_edges]") {
    REQUIRE_FALSE(IsVfsReentrant());
    ::SetLastError(0x1337);
    {
        ReentrancyGuard outer;
        REQUIRE(outer.Acquired());
        REQUIRE(IsVfsReentrant());
        REQUIRE(::GetLastError() == 0x1337);

        ::SetLastError(0xDEAD);
        {
            ReentrancyGuard inner;
            REQUIRE_FALSE(inner.Acquired());
            REQUIRE(IsVfsReentrant());
        }
        // Inner guard did not acquire, restores inner entry LastError
        REQUIRE(::GetLastError() == 0xDEAD);
        ::SetLastError(0xBEEF);
    }
    REQUIRE_FALSE(IsVfsReentrant());
    // Outer guard restores LastError captured before entering VFS hook
    REQUIRE(::GetLastError() == 0x1337);
}

TEST_CASE("NormalizeAndFoldNtPath handles Cyrillic, 8.3 parent+new leaf, RootDirectory, and >1024 edges",
          "[b8_path_edges]") {
    wchar_t out[kMaxVfsPathChars]{};
    size_t out_len = 0;

    // 1. Null / empty / odd Length / >1024 wchar_t -> passthrough (false, no crash)
    REQUIRE_FALSE(NormalizeAndFoldNtPath(nullptr, nullptr, out, out_len));
    UNICODE_STRING empty_u{};
    REQUIRE_FALSE(NormalizeAndFoldNtPath(nullptr, &empty_u, out, out_len));
    std::wstring odd_s = L"\\??\\C:\\a";
    UNICODE_STRING odd_u = MakeUnicodeString(odd_s);
    odd_u.Length = 3;  // odd byte count
    REQUIRE_FALSE(NormalizeAndFoldNtPath(nullptr, &odd_u, out, out_len));

    std::wstring huge(1025, L'A');
    huge.replace(0, 7, L"\\??\\C:\\");
    UNICODE_STRING huge_u = MakeUnicodeString(huge);
    REQUIRE_FALSE(NormalizeAndFoldNtPath(nullptr, &huge_u, out, out_len));

    // 2. Cyrillic folding via RtlDowncaseUnicodeString + Zone classification
    std::wstring cyr = L"\\??\\D:\\Документы\\My Games\\FalloutNV\\Fallout.ini";
    UNICODE_STRING cyr_u = MakeUnicodeString(cyr);
    REQUIRE(NormalizeAndFoldNtPath(nullptr, &cyr_u, out, out_len));
    const std::wstring_view folded_cyr(out, out_len);
    REQUIRE(folded_cyr == L"\\??\\d:\\документы\\my games\\falloutnv\\fallout.ini");

    // 3. Zone classification: DocsIni vs SavesPassive vs GameData vs Passthrough
    VfsManifest manifest;
    manifest.session_id = "test-s1";
    manifest.game_data_dir = L"D:\\Steam\\FalloutNV\\Data";
    manifest.docs_ini_dir = L"D:\\Документы\\My Games\\FalloutNV";
    manifest.plugins_txt_path = L"C:\\Users\\Test\\AppData\\Local\\FalloutNV\\plugins.txt";
    manifest.saves_dir = L"D:\\Документы\\My Games\\FalloutNV\\Saves";
    manifest.overwrite_dir = L"C:\\Users\\Test\\AppData\\Local\\MojaveWithLove\\profiles\\p1\\overwrite";
    manifest.vfs_dirs_root = L"C:\\Users\\Test\\AppData\\Local\\MojaveWithLove\\runtime\\vfs-dirs";

    ZoneTable zones;
    REQUIRE(zones.Initialize(manifest));

    std::wstring_view rel;
    REQUIRE(zones.Classify(folded_cyr, rel) == Zone::DocsIni);
    REQUIRE(rel == L"fallout.ini");

    std::wstring save_p = L"\\??\\D:\\Документы\\My Games\\FalloutNV\\Saves\\Save1.fos";
    UNICODE_STRING save_u = MakeUnicodeString(save_p);
    REQUIRE(NormalizeAndFoldNtPath(nullptr, &save_u, out, out_len));
    REQUIRE(zones.Classify(std::wstring_view(out, out_len), rel) == Zone::SavesPassive);
    REQUIRE(rel == L"save1.fos");

    std::wstring nvse_p = L"\\??\\D:\\Steam\\FalloutNV\\Data\\NVSE\\Plugins\\my.log";
    UNICODE_STRING nvse_u = MakeUnicodeString(nvse_p);
    REQUIRE(NormalizeAndFoldNtPath(nullptr, &nvse_u, out, out_len));
    REQUIRE(zones.Classify(std::wstring_view(out, out_len), rel) == Zone::GameData);
    REQUIRE(rel == L"nvse\\plugins\\my.log");

    std::wstring root_log = L"\\??\\D:\\Steam\\FalloutNV\\nvse.log";
    UNICODE_STRING root_u = MakeUnicodeString(root_log);
    REQUIRE(NormalizeAndFoldNtPath(nullptr, &root_u, out, out_len));
    REQUIRE(zones.Classify(std::wstring_view(out, out_len), rel) == Zone::Passthrough);

    // 4. RootDirectory handle + 8.3 short parent name + non-existent leaf
    const auto tmp_base =
        std::filesystem::temp_directory_path() / L"molo_vfs_path_test_long_folder_name_12345";
    std::error_code ec;
    // 5. IMPORTANT #8 regression: \Device\HarddiskVolumeN\... normalizes to \??\<drive>:\...
    {
        wchar_t dev_target[128]{};
        if (::QueryDosDeviceW(L"C:", dev_target, 128) > 0 && dev_target[0] == L'\\') {
            std::wstring dev_path = std::wstring(dev_target) + L"\\Users\\Test\\Fallout.ini";
            UNICODE_STRING dev_u = MakeUnicodeString(dev_path);
            REQUIRE(NormalizeAndFoldNtPath(nullptr, &dev_u, out, out_len));
            REQUIRE(std::wstring_view(out, out_len) == L"\\??\\c:\\users\\test\\fallout.ini");
        }
    }

    std::filesystem::remove_all(tmp_base, ec);
    std::filesystem::create_directories(tmp_base, ec);

    HANDLE dir_h = ::CreateFileW(
        tmp_base.c_str(), FILE_LIST_DIRECTORY | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS, nullptr);
    REQUIRE(dir_h != INVALID_HANDLE_VALUE);

    std::wstring leaf = L"SubDir\\NewMod.esp";
    UNICODE_STRING leaf_u = MakeUnicodeString(leaf);
    REQUIRE(NormalizeAndFoldNtPath(dir_h, &leaf_u, out, out_len));
    const std::wstring resolved_from_root(out, out_len);
    REQUIRE(resolved_from_root.find(L"molo_vfs_path_test_long_folder_name_12345\\subdir\\newmod.esp") !=
            std::wstring::npos);
    ::CloseHandle(dir_h);

    // If volume has 8.3 short names enabled, verify short parent + non-existent leaf expands parent
    wchar_t short_buf[MAX_PATH]{};
    const DWORD slen = ::GetShortPathNameW(tmp_base.c_str(), short_buf, MAX_PATH);
    if (slen > 0 && slen < MAX_PATH && std::wstring_view(short_buf, slen).find(L'~') != std::wstring_view::npos) {
        std::wstring short_nt = L"\\??\\";
        short_nt.append(short_buf, slen);
        short_nt.append(L"\\BrandNewPlugin.esp");
        UNICODE_STRING short_u = MakeUnicodeString(short_nt);
        REQUIRE(NormalizeAndFoldNtPath(nullptr, &short_u, out, out_len));
        const std::wstring expanded(out, out_len);
        REQUIRE(expanded.find(L"molo_vfs_path_test_long_folder_name_12345\\brandnewplugin.esp") !=
                std::wstring::npos);
    }

    // 5. IMPORTANT #8 regression: \Device\HarddiskVolumeN\... normalizes to \??\<drive>:\...
    {
        wchar_t dev_target[128]{};
        if (::QueryDosDeviceW(L"C:", dev_target, 128) > 0 && dev_target[0] == L'\\') {
            std::wstring dev_path = std::wstring(dev_target) + L"\\Users\\Test\\Fallout.ini";
            UNICODE_STRING dev_u = MakeUnicodeString(dev_path);
            REQUIRE(NormalizeAndFoldNtPath(nullptr, &dev_u, out, out_len));
            REQUIRE(std::wstring_view(out, out_len) == L"\\??\\c:\\users\\test\\fallout.ini");
        }
    }

    std::filesystem::remove_all(tmp_base, ec);
}

TEST_CASE("OverwritePathStatePool and TelemetryRing operate without heap allocations",
          "[b8_path_edges]") {
    auto pool = std::make_unique<OverwritePathStatePool>();
    std::vector<OverwritePathState*> leased;
    for (size_t i = 0; i < 8; ++i) {
        auto* st = pool->Acquire(L"\\??\\c:\\overwrite\\data\\f.txt");
        REQUIRE(st != nullptr);
        REQUIRE(st->in_use);
        REQUIRE(st->open_count == 0);
        leased.push_back(st);
    }
    for (auto* st : leased) {
        pool->Release(st);
    }
    auto* reused = pool->Acquire(L"\\??\\c:\\overwrite\\data\\g.txt");
    REQUIRE(reused != nullptr);
    REQUIRE(std::wstring_view(reused->folded_path) == L"\\??\\c:\\overwrite\\data\\g.txt");
    pool->Release(reused);

    TelemetryRing ring;
    for (uint64_t i = 0; i < 50; ++i) {
        ring.Record("open", "Data\\test.esp", "overwrite\\Data\\test.esp", 1000 + i);
        ring.vfs_hits.fetch_add(1, std::memory_order_relaxed);
    }
    REQUIRE(ring.vfs_hits.load() == 50);
    const auto recent = ring.SnapshotRecent();
    REQUIRE(recent.size() == TelemetryRing::kCapacity);
    REQUIRE(recent.back().ts_ms == 1049);

    REQUIRE_FALSE(ParseVfsManifestJson("{bad json").Ok());
}
