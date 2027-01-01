#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <winternl.h>

#include <atomic>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#include "molo/vfs_hooks.hpp"
#include "molo/vfs_manifest.hpp"
#include "molo/vfs_path.hpp"

using namespace molo::vfs;

namespace {

#ifndef STATUS_OBJECT_NAME_NOT_FOUND
constexpr NTSTATUS kStatusObjectNameNotFound = static_cast<NTSTATUS>(0xC0000034L);
#else
constexpr NTSTATUS kStatusObjectNameNotFound = STATUS_OBJECT_NAME_NOT_FOUND;
#endif
#ifndef STATUS_OBJECT_NAME_COLLISION
constexpr NTSTATUS kStatusObjectNameCollision = static_cast<NTSTATUS>(0xC0000035L);
#else
constexpr NTSTATUS kStatusObjectNameCollision = STATUS_OBJECT_NAME_COLLISION;
#endif

struct FILE_BASIC_INFORMATION_LOCAL {
    LARGE_INTEGER CreationTime;
    LARGE_INTEGER LastAccessTime;
    LARGE_INTEGER LastWriteTime;
    LARGE_INTEGER ChangeTime;
    ULONG FileAttributes;
    ULONG Reserved;
};

struct FILE_NETWORK_OPEN_INFORMATION_LOCAL {
    LARGE_INTEGER CreationTime;
    LARGE_INTEGER LastAccessTime;
    LARGE_INTEGER LastWriteTime;
    LARGE_INTEGER ChangeTime;
    LARGE_INTEGER AllocationSize;
    LARGE_INTEGER EndOfFile;
    ULONG FileAttributes;
    ULONG Reserved;
};

using NtCreateFileFn = NTSTATUS(NTAPI*)(
    PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES, PIO_STATUS_BLOCK, PLARGE_INTEGER, ULONG, ULONG, ULONG,
    ULONG, PVOID, ULONG);
using NtOpenFileFn = NTSTATUS(NTAPI*)(
    PHANDLE, ACCESS_MASK, POBJECT_ATTRIBUTES, PIO_STATUS_BLOCK, ULONG, ULONG);
using NtQueryAttributesFileFn = NTSTATUS(NTAPI*)(POBJECT_ATTRIBUTES, FILE_BASIC_INFORMATION_LOCAL*);
using NtQueryFullAttributesFileFn =
    NTSTATUS(NTAPI*)(POBJECT_ATTRIBUTES, FILE_NETWORK_OPEN_INFORMATION_LOCAL*);
using NtQueryDirectoryFileFn = NTSTATUS(NTAPI*)(
    HANDLE, HANDLE, PIO_APC_ROUTINE, PVOID, PIO_STATUS_BLOCK, PVOID, ULONG, ULONG, BOOLEAN,
    PUNICODE_STRING, BOOLEAN);
using NtQueryDirectoryFileExFn = NTSTATUS(NTAPI*)(
    HANDLE, HANDLE, PIO_APC_ROUTINE, PVOID, PIO_STATUS_BLOCK, PVOID, ULONG, ULONG, ULONG,
    PUNICODE_STRING);
using NtSetInformationFileFn = NTSTATUS(NTAPI*)(
    HANDLE, PIO_STATUS_BLOCK, PVOID, ULONG, ULONG);
using NtCloseFn = NTSTATUS(NTAPI*)(HANDLE);

struct NtApi {
    NtCreateFileFn create_file = nullptr;
    NtOpenFileFn open_file = nullptr;
    NtQueryAttributesFileFn query_attrs = nullptr;
    NtQueryFullAttributesFileFn query_full_attrs = nullptr;
    NtQueryDirectoryFileFn query_dir = nullptr;
    NtQueryDirectoryFileExFn query_dir_ex = nullptr;
    NtSetInformationFileFn set_info = nullptr;
    NtCloseFn close = nullptr;

    NtApi() {
        HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
        create_file = reinterpret_cast<NtCreateFileFn>(::GetProcAddress(ntdll, "NtCreateFile"));
        open_file = reinterpret_cast<NtOpenFileFn>(::GetProcAddress(ntdll, "NtOpenFile"));
        query_attrs =
            reinterpret_cast<NtQueryAttributesFileFn>(::GetProcAddress(ntdll, "NtQueryAttributesFile"));
        query_full_attrs = reinterpret_cast<NtQueryFullAttributesFileFn>(
            ::GetProcAddress(ntdll, "NtQueryFullAttributesFile"));
        query_dir =
            reinterpret_cast<NtQueryDirectoryFileFn>(::GetProcAddress(ntdll, "NtQueryDirectoryFile"));
        query_dir_ex = reinterpret_cast<NtQueryDirectoryFileExFn>(
            ::GetProcAddress(ntdll, "NtQueryDirectoryFileEx"));
        set_info =
            reinterpret_cast<NtSetInformationFileFn>(::GetProcAddress(ntdll, "NtSetInformationFile"));
        close = reinterpret_cast<NtCloseFn>(::GetProcAddress(ntdll, "NtClose"));
    }
};

std::wstring ToNtPath(const std::filesystem::path& p) {
    return L"\\??\\" + p.wstring();
}

void WriteBytes(const std::filesystem::path& p, std::string_view data) {
    std::error_code ec;
    if (p.has_parent_path()) {
        std::filesystem::create_directories(p.parent_path(), ec);
    }
    std::ofstream f(p, std::ios::binary | std::ios::trunc);
    f.write(data.data(), static_cast<std::streamsize>(data.size()));
}

std::string ReadBytesRaw(const std::filesystem::path& p) {
    // Use ReentrancyGuard so test assertions inspect the real physical disk state!
    ReentrancyGuard guard;
    std::ifstream f(p, std::ios::binary);
    if (!f) {
        return {};
    }
    std::ostringstream ss;
    ss << f.rdbuf();
    return ss.str();
}

bool ExistsPhysical(const std::filesystem::path& p) {
    ReentrancyGuard guard;
    return ::GetFileAttributesW(p.c_str()) != INVALID_FILE_ATTRIBUTES;
}

DWORD PhysicalAttrs(const std::filesystem::path& p) {
    ReentrancyGuard guard;
    return ::GetFileAttributesW(p.c_str());
}

struct VfsTestSandbox {
    std::filesystem::path root;
    std::filesystem::path game_data;
    std::filesystem::path docs_ini;
    std::filesystem::path saves_dir;
    std::filesystem::path plugins_txt;
    std::filesystem::path overwrite_dir;
    std::filesystem::path vfs_dirs_root;
    std::filesystem::path layer1_data;
    std::filesystem::path shim_dll;
    VfsManifest manifest;

    explicit VfsTestSandbox(const wchar_t* tag) {
        root = std::filesystem::temp_directory_path() /
               (std::wstring(L"molo_vfs_hooks_") + tag + L"_" +
                std::to_wstring(::GetCurrentProcessId()));
        CleanupPhysical();
        game_data = root / L"GameDir" / L"Data";
        docs_ini = root / L"Документы" / L"My Games" / L"FalloutNV";
        saves_dir = docs_ini / L"Saves";
        plugins_txt = root / L"LocalApp" / L"FalloutNV" / L"plugins.txt";
        overwrite_dir = root / L"MoLo" / L"profiles" / L"p1" / L"overwrite";
        vfs_dirs_root = root / L"MoLo" / L"runtime" / L"vfs-dirs";
        layer1_data = root / L"MoLo" / L"plugins" / L"mod_a" / L"assets" / L"data";
        shim_dll = root / L"MoLo" / L"runtime" / L"molo_xnvse_shim.dll";

        std::error_code ec;
        std::filesystem::create_directories(game_data, ec);
        std::filesystem::create_directories(saves_dir, ec);
        std::filesystem::create_directories(overwrite_dir, ec);
        std::filesystem::create_directories(vfs_dirs_root, ec);
        std::filesystem::create_directories(layer1_data, ec);

        WriteBytes(game_data / L"FalloutNV.esm", "ESM_ORIGINAL_CONTENT");
        WriteBytes(game_data / L"existing.txt", "LOWER_EXISTING");
        WriteBytes(docs_ini / L"Fallout.ini", "[Display]\nfDefaultFOV=75.0000\n");
        ::SetFileAttributesW((docs_ini / L"Fallout.ini").c_str(), FILE_ATTRIBUTE_READONLY);
        WriteBytes(plugins_txt, "FalloutNV.esm\r\n");
        WriteBytes(layer1_data / L"mod_only.esp", "MOD_A_DATA");
        WriteBytes(shim_dll, "VIRTUAL_SHIM_BINARY");

        manifest.session_id = "test-vfs";
        manifest.game_data_dir = game_data.wstring();
        manifest.docs_ini_dir = docs_ini.wstring();
        manifest.plugins_txt_path = plugins_txt.wstring();
        manifest.saves_dir = saves_dir.wstring();
        manifest.overwrite_dir = overwrite_dir.wstring();
        manifest.vfs_dirs_root = vfs_dirs_root.wstring();
        manifest.xnvse_shim_path = shim_dll.wstring();
        manifest.layers.push_back(VfsLayer{"data", layer1_data.wstring(), 100, "mod_a"});

        REQUIRE(InstallAndArmNtHooks(manifest));
    }

    ~VfsTestSandbox() {
        ResetVfsStateForTest();
        CleanupPhysical();
    }

    void CleanupPhysical() {
        ReentrancyGuard guard;
        std::error_code ec;
        if (std::filesystem::exists(root, ec)) {
            for (const auto& entry : std::filesystem::recursive_directory_iterator(root, ec)) {
                ::SetFileAttributesW(entry.path().c_str(), FILE_ATTRIBUTE_NORMAL);
            }
            std::filesystem::remove_all(root, ec);
        }
    }
};

}  // namespace

TEST_CASE("B1: Creating dispositions redirect to overwrite regardless of DesiredAccess and NVSE shim wins",
          "[b1_creating_dispositions]") {
    VfsTestSandbox sb(L"b1");
    NtApi nt;

    const ULONG disps[4] = {FILE_CREATE, FILE_OPEN_IF, FILE_OVERWRITE_IF, FILE_SUPERSEDE};
    const wchar_t* names[4] = {
        L"new_create.txt", L"new_open_if.txt", L"new_overwrite_if.txt", L"new_supersede.txt"};

    for (int i = 0; i < 4; ++i) {
        std::wstring nt_p = ToNtPath(sb.game_data / names[i]);
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;

        const NTSTATUS st = nt.create_file(
            &h, FILE_READ_ATTRIBUTES | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE, disps[i], FILE_NON_DIRECTORY_FILE, nullptr, 0);
        REQUIRE(NT_SUCCESS(st));
        REQUIRE(h != nullptr);
        nt.close(h);

        REQUIRE_FALSE(ExistsPhysical(sb.game_data / names[i]));
        REQUIRE(ExistsPhysical(sb.overwrite_dir / L"data" / names[i]));
    }

    // Creating Data\NVSE\Plugins\my.log MUST go to overwrite\data\nvse\plugins\my.log, NEVER vfs_dirs_root!
    {
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"NVSE" / L"Plugins" / L"my.log").c_str(), GENERIC_WRITE,
            FILE_SHARE_READ, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        DWORD written = 0;
        REQUIRE(::WriteFile(h, "hello", 5, &written, nullptr) == TRUE);
        ::CloseHandle(h);
        REQUIRE_FALSE(ExistsPhysical(sb.game_data / L"NVSE" / L"Plugins" / L"my.log"));
        REQUIRE_FALSE(ExistsPhysical(sb.vfs_dirs_root / L"data" / L"nvse" / L"plugins" / L"my.log"));
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"data" / L"nvse" / L"plugins" / L"my.log") == "hello");
    }

    // Virtual molo_xnvse_shim.dll wins even if a decoy exists on disk in GameDir\Data\NVSE\Plugins!
    {
        {
            ReentrancyGuard guard;
            WriteBytes(sb.game_data / L"NVSE" / L"Plugins" / L"molo_xnvse_shim.dll", "DECOY_DISK");
        }
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"NVSE" / L"Plugins" / L"molo_xnvse_shim.dll").c_str(), GENERIC_READ,
            FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        char buf[64]{};
        DWORD got = 0;
        REQUIRE(::ReadFile(h, buf, sizeof(buf), &got, nullptr) == TRUE);
        ::CloseHandle(h);
        REQUIRE(std::string(buf, got) == "VIRTUAL_SHIM_BINARY");
    }
}

TEST_CASE("B2: MAXIMUM_ALLOWED never triggers eager CoW and ReadOnly Fallout.ini stays untouched on disk",
          "[b2_maximum_allowed_no_cow]") {
    VfsTestSandbox sb(L"b2");
    NtApi nt;

    // 1. MAXIMUM_ALLOWED on all 3 protected zones -> 0 CoW, write attempts denied
    const std::filesystem::path targets[3] = {
        sb.game_data / L"FalloutNV.esm",
        sb.docs_ini / L"Fallout.ini",
        sb.plugins_txt,
    };
    for (const auto& t : targets) {
        std::wstring nt_p = ToNtPath(t);
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;
        const NTSTATUS st = nt.open_file(
            &h, MAXIMUM_ALLOWED, &oa, &iosb, FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_SYNCHRONOUS_IO_NONALERT);
        REQUIRE(NT_SUCCESS(st));
        DWORD written = 0;
        REQUIRE(::WriteFile(h, "X", 1, &written, nullptr) == FALSE);
        nt.close(h);
    }
    REQUIRE(GetVfsStatusSnapshot().vfs_cow_count == 0);

    // 2. NtQueryAttributesFile & NtQueryFullAttributesFile strip FILE_ATTRIBUTE_READONLY on virtual Fallout.ini
    {
        std::wstring nt_p = ToNtPath(sb.docs_ini / L"Fallout.ini");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);

        FILE_BASIC_INFORMATION_LOCAL basic{};
        REQUIRE(NT_SUCCESS(nt.query_attrs(&oa, &basic)));
        REQUIRE((basic.FileAttributes & FILE_ATTRIBUTE_READONLY) == 0);

        FILE_NETWORK_OPEN_INFORMATION_LOCAL full{};
        REQUIRE(NT_SUCCESS(nt.query_full_attrs(&oa, &full)));
        REQUIRE((full.FileAttributes & FILE_ATTRIBUTE_READONLY) == 0);
    }

    // 3. Explicit FILE_WRITE_DATA on ReadOnly Fallout.ini triggers eager CoW -> physical file stays ReadOnly & intact!
    {
        HANDLE h = ::CreateFileW(
            (sb.docs_ini / L"Fallout.ini").c_str(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ,
            nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        const char* patched = "[Display]\nfDefaultFOV=90.0000\n";
        DWORD written = 0;
        REQUIRE(::WriteFile(h, patched, static_cast<DWORD>(std::strlen(patched)), &written, nullptr) ==
                TRUE);
        ::CloseHandle(h);

        REQUIRE(GetVfsStatusSnapshot().vfs_cow_count >= 1);
        REQUIRE((PhysicalAttrs(sb.docs_ini / L"Fallout.ini") & FILE_ATTRIBUTE_READONLY) != 0);
        REQUIRE(ReadBytesRaw(sb.docs_ini / L"Fallout.ini") == "[Display]\nfDefaultFOV=75.0000\n");
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"docs_ini" / L"fallout.ini") == patched);
    }
}

TEST_CASE("B3: FILE_CREATE collision, FILE_OVERWRITE without CoW, and whiteout check before DELETE strip",
          "[b3_dispositions_and_posix_whiteout]") {
    VfsTestSandbox sb(L"b3");
    NtApi nt;

    // 1. FILE_CREATE on existing lower file -> STATUS_OBJECT_NAME_COLLISION
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"existing.txt");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;
        const NTSTATUS st = nt.create_file(
            &h, GENERIC_WRITE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ, FILE_CREATE, FILE_NON_DIRECTORY_FILE, nullptr, 0);
        REQUIRE(st == kStatusObjectNameCollision);
    }

    // 2. FILE_OVERWRITE on lower file redirects to FILE_OVERWRITE_IF in overwrite\ WITHOUT CoW
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"existing.txt");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;
        const NTSTATUS st = nt.create_file(
            &h, GENERIC_WRITE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ, FILE_OVERWRITE, FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
            nullptr, 0);
        REQUIRE(NT_SUCCESS(st));
        DWORD written = 0;
        REQUIRE(::WriteFile(h, "OVERWRITTEN", 11, &written, nullptr) == TRUE);
        nt.close(h);

        REQUIRE(GetVfsStatusSnapshot().vfs_cow_count == 0);
        REQUIRE(ReadBytesRaw(sb.game_data / L"existing.txt") == "LOWER_EXISTING");
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"data" / L"existing.txt") == "OVERWRITTEN");
    }

    // 3. FILE_OPEN with DELETE + FILE_DELETE_ON_CLOSE on lower file -> whiteout, second DELETE open -> NOT_FOUND!
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"FalloutNV.esm");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;
        const NTSTATUS st = nt.create_file(
            &h, DELETE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_OPEN,
            FILE_DELETE_ON_CLOSE, nullptr, 0);
        REQUIRE(NT_SUCCESS(st));
        nt.close(h);

        // Physical file untouched, virtual file whited-out!
        REQUIRE(ReadBytesRaw(sb.game_data / L"FalloutNV.esm") == "ESM_ORIGINAL_CONTENT");

        // Second FILE_OPEN with DELETE MUST see whiteout BEFORE stripping DELETE -> STATUS_OBJECT_NAME_NOT_FOUND!
        HANDLE h2 = nullptr;
        const NTSTATUS st2 = nt.open_file(
            &h2, DELETE | SYNCHRONIZE, &oa, &iosb, FILE_SHARE_DELETE, FILE_NON_DIRECTORY_FILE);
        REQUIRE(st2 == kStatusObjectNameNotFound);

        // FILE_OVERWRITE on whited-out file -> NOT_FOUND; FILE_OVERWRITE_IF -> recreates & clears whiteout!
        const NTSTATUS st3 = nt.create_file(
            &h2, GENERIC_WRITE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ, FILE_OVERWRITE, FILE_NON_DIRECTORY_FILE, nullptr, 0);
        REQUIRE(st3 == kStatusObjectNameNotFound);

        const NTSTATUS st4 = nt.create_file(
            &h2, GENERIC_WRITE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ, FILE_OVERWRITE_IF, FILE_NON_DIRECTORY_FILE, nullptr, 0);
        REQUIRE(NT_SUCCESS(st4));
        nt.close(h2);
        REQUIRE(ExistsPhysical(sb.overwrite_dir / L"data" / L"falloutnv.esm"));
    }
}

TEST_CASE("B7: NtQueryDirectoryFile/Ex merges 3 layers across all 8 info classes with SEH & status codes",
          "[b7_query_directory_all_8_classes]") {
    VfsTestSandbox sb(L"b7");
    NtApi nt;

    // Seed lower file to whiteout, overwrite override of existing.txt, overwrite-only file, and decoy shim
    {
        ReentrancyGuard guard;
        WriteBytes(sb.game_data / L"whited_out.txt", "SECRET_LOWER");
        WriteBytes(sb.game_data / L"NVSE" / L"Plugins" / L"molo_xnvse_shim.dll", "SHORT");
    }
    // Create overwrite-only file & overwrite existing.txt with distinct length (25 bytes)
    {
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"ov_only.esp").c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(h, "OV_ESP_PAYLOAD", 14, &w, nullptr);
        ::CloseHandle(h);
    }
    {
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(h, "OVERWRITE_LONGER_CONTENT!", 25, &w, nullptr);
        ::CloseHandle(h);
    }
    // Whiteout whited_out.txt via FILE_DELETE_ON_CLOSE
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"whited_out.txt");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};
        HANDLE h = nullptr;
        REQUIRE(NT_SUCCESS(nt.create_file(
            &h, DELETE | SYNCHRONIZE, &oa, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_OPEN,
            FILE_DELETE_ON_CLOSE, nullptr, 0)));
        nt.close(h);
    }

    // Open game_data directory handle
    HANDLE dir_h = ::CreateFileW(
        sb.game_data.c_str(), FILE_LIST_DIRECTORY | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS, nullptr);
    REQUIRE(dir_h != INVALID_HANDLE_VALUE);

    // Exercise ALL 8 NT directory info classes!
    const ULONG classes[8] = {1, 2, 3, 12, 37, 38, 60, 63};
    const size_t name_offsets[8] = {64, 68, 94, 12, 104, 80, 88, 114};
    const size_t name_len_offsets[8] = {60, 60, 60, 8, 60, 60, 60, 60};

    for (int ci = 0; ci < 8; ++ci) {
        std::vector<uint8_t> buf(16384, 0);
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt.query_dir(
            dir_h, nullptr, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()),
            classes[ci], FALSE, nullptr, TRUE);
        REQUIRE(NT_SUCCESS(st));
        REQUIRE(iosb.Information > 0);

        std::vector<std::wstring> names;
        uint64_t existing_size = 0;
        size_t off = 0;
        for (;;) {
            REQUIRE((off % 8) == 0);
            uint32_t next_off = 0;
            std::memcpy(&next_off, buf.data() + off, sizeof(next_off));
            if (next_off != 0) {
                REQUIRE((next_off % 8) == 0);
            }
            uint32_t fname_bytes = 0;
            std::memcpy(&fname_bytes, buf.data() + off + name_len_offsets[ci], sizeof(fname_bytes));
            const auto* fname_ptr =
                reinterpret_cast<const wchar_t*>(buf.data() + off + name_offsets[ci]);
            std::wstring name(fname_ptr, fname_bytes / sizeof(wchar_t));
            std::wstring lower_name = name;
            FoldUnicodeInPlace(lower_name.data(), lower_name.size());
            names.push_back(lower_name);

            if (lower_name == L"existing.txt" && classes[ci] != 12) {
                // EndOfFile is at offset 40 in classes 1,2,3,37,38,60,63
                std::memcpy(&existing_size, buf.data() + off + 40, sizeof(existing_size));
            }
            if (next_off == 0) {
                break;
            }
            off += next_off;
        }

        // Verify 3-layer merge, deduplication (existing.txt once with overwrite size 25), and whiteout hiding!
        int existing_count = 0;
        bool has_mod_only = false;
        bool has_ov_only = false;
        bool has_esm = false;
        bool has_whited = false;
        for (const auto& n : names) {
            if (n == L"existing.txt") ++existing_count;
            if (n == L"mod_only.esp") has_mod_only = true;
            if (n == L"ov_only.esp") has_ov_only = true;
            if (n == L"falloutnv.esm") has_esm = true;
            if (n == L"whited_out.txt") has_whited = true;
        }
        REQUIRE(existing_count == 1);
        if (classes[ci] != 12) {
            REQUIRE(existing_size == 25);
        }
        REQUIRE(has_mod_only);
        REQUIRE(has_ov_only);
        REQUIRE(has_esm);
        REQUIRE_FALSE(has_whited);
    }

    // Edge statuses: tiny buffer -> STATUS_INFO_LENGTH_MISMATCH
    {
        uint8_t tiny[4]{};
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st =
            nt.query_dir(dir_h, nullptr, nullptr, nullptr, &iosb, tiny, sizeof(tiny), 3, TRUE, nullptr, TRUE);
        REQUIRE(st == static_cast<NTSTATUS>(0xC0000004L));
    }

    // Partial 1st entry filename -> STATUS_BUFFER_OVERFLOW (FileNamesInformation header = 12B, 14B fits 1 wchar!)
    {
        std::wstring pat = L"mod_only.esp";
        UNICODE_STRING pat_u{};
        pat_u.Buffer = pat.data();
        pat_u.Length = static_cast<USHORT>(pat.size() * sizeof(wchar_t));
        pat_u.MaximumLength = static_cast<USHORT>((pat.size() + 1) * sizeof(wchar_t));
        uint8_t small_buf[16]{};
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt.query_dir(
            dir_h, nullptr, nullptr, nullptr, &iosb, small_buf, sizeof(small_buf), 12, TRUE, &pat_u, TRUE);
        REQUIRE(st == static_cast<NTSTATUS>(0x80000005L));
    }

    // Sticky wildcard *.esp + STATUS_NO_MORE_FILES + NtQueryDirectoryFileEx Event + QueryFlags
    {
        std::wstring pat = L"*.esp";
        UNICODE_STRING pat_u{};
        pat_u.Buffer = pat.data();
        pat_u.Length = static_cast<USHORT>(pat.size() * sizeof(wchar_t));
        pat_u.MaximumLength = static_cast<USHORT>((pat.size() + 1) * sizeof(wchar_t));

        HANDLE ev = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
        REQUIRE(ev != nullptr);
        std::vector<uint8_t> buf(4096, 0);
        IO_STATUS_BLOCK iosb{};

        // First call with *.esp & SL_RESTART_SCAN | SL_RETURN_SINGLE_ENTRY
        NTSTATUS st = nt.query_dir_ex != nullptr
                          ? nt.query_dir_ex(
                                dir_h, ev, nullptr, nullptr, &iosb, buf.data(),
                                static_cast<ULONG>(buf.size()), 12, 0x03, &pat_u)
                          : nt.query_dir(
                                dir_h, ev, nullptr, nullptr, &iosb, buf.data(),
                                static_cast<ULONG>(buf.size()), 12, TRUE, &pat_u, TRUE);
        REQUIRE(NT_SUCCESS(st));
        REQUIRE(::WaitForSingleObject(ev, 0) == WAIT_OBJECT_0);
        ::ResetEvent(ev);

        // Second call with FileName = nullptr, RestartScan = FALSE -> sticky *.esp yields 2nd .esp
        st = nt.query_dir(
            dir_h, ev, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()), 12,
            TRUE, nullptr, FALSE);
        REQUIRE(NT_SUCCESS(st));
        REQUIRE(::WaitForSingleObject(ev, 0) == WAIT_OBJECT_0);

        // Third call -> STATUS_NO_MORE_FILES
        st = nt.query_dir(
            dir_h, nullptr, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()), 12,
            TRUE, nullptr, FALSE);
        REQUIRE(st == static_cast<NTSTATUS>(0x80000006L));
        ::CloseHandle(ev);
    }

    // Empty initial match -> STATUS_NO_SUCH_FILE
    {
        std::wstring pat = L"*.doesnotexist";
        UNICODE_STRING pat_u{};
        pat_u.Buffer = pat.data();
        pat_u.Length = static_cast<USHORT>(pat.size() * sizeof(wchar_t));
        pat_u.MaximumLength = static_cast<USHORT>((pat.size() + 1) * sizeof(wchar_t));
        std::vector<uint8_t> buf(4096, 0);
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt.query_dir(
            dir_h, nullptr, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()), 12,
            FALSE, &pat_u, TRUE);
        REQUIRE(st == static_cast<NTSTATUS>(0xC000000FL));
    }

    // Invalid user buffer pointer -> POD SEH catches AV and returns STATUS_ACCESS_VIOLATION!
    {
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt.query_dir(
            dir_h, nullptr, nullptr, nullptr, &iosb, reinterpret_cast<PVOID>(0x00000010), 4096, 12,
            FALSE, nullptr, TRUE);
        REQUIRE(st == static_cast<NTSTATUS>(0xC0000005L));
    }

    ::CloseHandle(dir_h);

    // Virtual NVSE\Plugins directory surfaces virtual molo_xnvse_shim.dll with virtual shim size (19 B, NOT 5 B decoy!)
    {
        HANDLE nvse_h = ::CreateFileW(
            (sb.game_data / L"NVSE" / L"Plugins").c_str(), FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS, nullptr);
        REQUIRE(nvse_h != INVALID_HANDLE_VALUE);
        std::vector<uint8_t> buf(8192, 0);
        IO_STATUS_BLOCK iosb{};
        REQUIRE(NT_SUCCESS(nt.query_dir(
            nvse_h, nullptr, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()), 3,
            FALSE, nullptr, TRUE)));
        bool saw_virtual_shim = false;
        size_t off = 0;
        for (;;) {
            uint32_t next_off = 0;
            uint32_t fname_bytes = 0;
            uint64_t fsize = 0;
            std::memcpy(&next_off, buf.data() + off, 4);
            std::memcpy(&fsize, buf.data() + off + 40, 8);
            std::memcpy(&fname_bytes, buf.data() + off + 60, 4);
            std::wstring name(
                reinterpret_cast<const wchar_t*>(buf.data() + off + 94),
                fname_bytes / sizeof(wchar_t));
            FoldUnicodeInPlace(name.data(), name.size());
            if (name == L"molo_xnvse_shim.dll") {
                REQUIRE(fsize == 19);  // "VIRTUAL_SHIM_BINARY"
                saw_virtual_shim = true;
            }
            if (next_off == 0) break;
            off += next_off;
        }
        REQUIRE(saw_virtual_shim);
        ::CloseHandle(nvse_h);
    }

    // Virtual DocsIni directory enumeration clears FILE_ATTRIBUTE_READONLY on Fallout.ini!
    {
        HANDLE docs_h = ::CreateFileW(
            sb.docs_ini.c_str(), FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS, nullptr);
        REQUIRE(docs_h != INVALID_HANDLE_VALUE);
        std::vector<uint8_t> buf(8192, 0);
        IO_STATUS_BLOCK iosb{};
        REQUIRE(NT_SUCCESS(nt.query_dir(
            docs_h, nullptr, nullptr, nullptr, &iosb, buf.data(), static_cast<ULONG>(buf.size()), 3,
            FALSE, nullptr, TRUE)));
        bool saw_ini = false;
        size_t off = 0;
        for (;;) {
            uint32_t next_off = 0;
            uint32_t attrs = 0;
            uint32_t fname_bytes = 0;
            std::memcpy(&next_off, buf.data() + off, 4);
            std::memcpy(&attrs, buf.data() + off + 56, 4);
            std::memcpy(&fname_bytes, buf.data() + off + 60, 4);
            std::wstring name(
                reinterpret_cast<const wchar_t*>(buf.data() + off + 94),
                fname_bytes / sizeof(wchar_t));
            FoldUnicodeInPlace(name.data(), name.size());
            if (name == L"fallout.ini") {
                REQUIRE((attrs & FILE_ATTRIBUTE_READONLY) == 0);
                saw_ini = true;
            }
            if (next_off == 0) break;
            off += next_off;
        }
        REQUIRE(saw_ini);
        ::CloseHandle(docs_h);
    }
}

TEST_CASE("B4: 2-handle OverwritePathState anti-zombie, protected Disposition/POSIX rollback, and passive Saves ring",
          "[b4_two_handle_anti_zombie]") {
    VfsTestSandbox sb(L"b4");
    NtApi nt;

    // 1. Trigger CoW on lower existing.txt -> now present in BOTH game_data and overwrite\Data
    {
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        REQUIRE(::WriteFile(h, "COW_COPY", 8, &w, nullptr) == TRUE);
        ::CloseHandle(h);
        REQUIRE(ExistsPhysical(sb.overwrite_dir / L"Data" / L"existing.txt"));
    }

    // 2. 2-handle anti-zombie (Review Focus #1):
    //    Handle A opens with FILE_DELETE_ON_CLOSE; Handle B opens concurrently.
    //    Close A first -> delete_pending latched, NOT yet whited out; Close B -> open_count 1->0 -> whiteout!
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"existing.txt");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};

        HANDLE hA = nullptr;
        REQUIRE(NT_SUCCESS(nt.create_file(
            &hA, DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, &oa, &iosb, nullptr,
            FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN, FILE_DELETE_ON_CLOSE | FILE_NON_DIRECTORY_FILE, nullptr, 0)));

        HANDLE hB = nullptr;
        REQUIRE(NT_SUCCESS(nt.open_file(
            &hB, FILE_READ_DATA | SYNCHRONIZE, &oa, &iosb,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_NON_DIRECTORY_FILE)));

        // Close A while B is still open: whiteout MUST NOT happen prematurely!
        nt.close(hA);
        REQUIRE(ActiveOverwritePathStateCount() >= 1);

        // Close B -> open_count drops 1->0 -> NTFS deletes overwrite copy -> whiteout prevents lower zombie resurrection!
        nt.close(hB);
        REQUIRE(ActiveOverwritePathStateCount() == 0);

        FILE_BASIC_INFORMATION_LOCAL basic{};
        REQUIRE(nt.query_attrs(&oa, &basic) == kStatusObjectNameNotFound);
        // Physical lower file in <GameDir>\Data MUST remain untouched!
        REQUIRE(ReadBytesRaw(sb.game_data / L"existing.txt") == "LOWER_EXISTING");
    }

    // 3. Protected handle FileDispositionInformation (13) & FileDispositionInformationEx (64) POSIX + rollback
    {
        std::wstring nt_p = ToNtPath(sb.game_data / L"FalloutNV.esm");
        UNICODE_STRING u{};
        u.Buffer = nt_p.data();
        u.Length = static_cast<USHORT>(nt_p.size() * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((nt_p.size() + 1) * sizeof(wchar_t));
        OBJECT_ATTRIBUTES oa{};
        InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);
        IO_STATUS_BLOCK iosb{};

        // Without DELETE access -> STATUS_ACCESS_DENIED
        HANDLE hNoDel = nullptr;
        REQUIRE(NT_SUCCESS(nt.open_file(
            &hNoDel, FILE_READ_DATA | SYNCHRONIZE, &oa, &iosb,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_NON_DIRECTORY_FILE)));
        uint8_t del_flag = 1;
        REQUIRE(nt.set_info(hNoDel, &iosb, &del_flag, sizeof(del_flag), 13) ==
                static_cast<NTSTATUS>(0xC0000022L));
        nt.close(hNoDel);

        // With DELETE access -> POSIX_SEMANTICS commits immediate whiteout, then DO_NOT_DELETE rolls it back!
        HANDLE hDel = nullptr;
        REQUIRE(NT_SUCCESS(nt.open_file(
            &hDel, DELETE | SYNCHRONIZE, &oa, &iosb,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_NON_DIRECTORY_FILE)));
        uint32_t posix_del = 0x3;  // FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
        REQUIRE(NT_SUCCESS(nt.set_info(hDel, &iosb, &posix_del, sizeof(posix_del), 64)));

        FILE_BASIC_INFORMATION_LOCAL basic{};
        REQUIRE(nt.query_attrs(&oa, &basic) == kStatusObjectNameNotFound);

        uint32_t undo_del = 0x0;  // FILE_DISPOSITION_FLAG_DO_NOT_DELETE
        REQUIRE(NT_SUCCESS(nt.set_info(hDel, &iosb, &undo_del, sizeof(undo_del), 64)));
        REQUIRE(NT_SUCCESS(nt.query_attrs(&oa, &basic)));
        nt.close(hDel);
        REQUIRE(NT_SUCCESS(nt.query_attrs(&oa, &basic)));
        REQUIRE(ReadBytesRaw(sb.game_data / L"FalloutNV.esm") == "ESM_ORIGINAL_CONTENT");
    }

    // 4. Passive Saves\ ring: write-close emits save.event; .tmp and read-only open emit 0 events
    {
        (void)DrainPendingSaveEvents();
        HANDLE hSave = ::CreateFileW(
            (sb.saves_dir / L"Save1.fos").c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hSave != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(hSave, "FO3SAVEGAME", 11, &w, nullptr);
        ::CloseHandle(hSave);

        const auto evs = DrainPendingSaveEvents();
        REQUIRE(evs.size() == 1);
        REQUIRE(evs[0].event_kind == "saved");
        REQUIRE(evs[0].source == "vfs_ntclose");

        // .tmp write-close -> ignored
        HANDLE hTmp = ::CreateFileW(
            (sb.saves_dir / L"Save2.fos.tmp").c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hTmp != INVALID_HANDLE_VALUE);
        ::CloseHandle(hTmp);
        REQUIRE(DrainPendingSaveEvents().empty());

        // Read-only open (Load Menu) -> ignored
        HANDLE hRo = ::CreateFileW(
            (sb.saves_dir / L"Save1.fos").c_str(), GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hRo != INVALID_HANDLE_VALUE);
        ::CloseHandle(hRo);
        REQUIRE(DrainPendingSaveEvents().empty());
    }
}

TEST_CASE("B9: 16-thread x 6250-op (100k ops) VFS stress completes with 0 leaks and 0 deadlocks",
          "[b9_multithread_100k_stress]") {
    VfsTestSandbox sb(L"b9");
    constexpr int kThreads = 16;
    constexpr int kOpsPerThread = 6250;

    std::atomic<int> failures{0};
    std::vector<std::thread> workers;
    workers.reserve(kThreads);

    for (int t = 0; t < kThreads; ++t) {
        workers.emplace_back([&, t]() {
            const std::filesystem::path target_ro = sb.game_data / L"FalloutNV.esm";
            const std::filesystem::path target_ini = sb.docs_ini / L"Fallout.ini";
            for (int i = 0; i < kOpsPerThread; ++i) {
                const auto& p = ((i + t) % 2 == 0) ? target_ro : target_ini;
                HANDLE h = ::CreateFileW(
                    p.c_str(), FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL, nullptr);
                if (h == INVALID_HANDLE_VALUE) {
                    failures.fetch_add(1, std::memory_order_relaxed);
                    continue;
                }
                ::CloseHandle(h);
            }
        });
    }
    for (auto& w : workers) {
        w.join();
    }
    REQUIRE(failures.load() == 0);
    REQUIRE(ActiveVfsHandleCount() == 0);
    REQUIRE(ActiveOverwritePathStateCount() == 0);
    REQUIRE((PhysicalAttrs(sb.docs_ini / L"Fallout.ini") & FILE_ATTRIBUTE_READONLY) != 0);
}

TEST_CASE("B5: Complete 2x2 non-destructive FileRenameInformation matrix, RootDirectory, and Saves rename",
          "[b5_rename_2x2_matrix]") {
    VfsTestSandbox sb(L"b5");
    NtApi nt;

    // Case 1: %TEMP% -> Data\ using non-null RootDirectory handle on FileRenameInformation (10)
    {
        const auto temp_src = sb.root / L"temp_src.txt";
        {
            ReentrancyGuard guard;
            WriteBytes(temp_src, "FROM_TEMP_CASE1");
        }
        HANDLE dir_h = ::CreateFileW(
            sb.game_data.c_str(), FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS, nullptr);
        REQUIRE(dir_h != INVALID_HANDLE_VALUE);

        HANDLE src_h = ::CreateFileW(
            temp_src.c_str(), DELETE | FILE_READ_DATA | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(src_h != INVALID_HANDLE_VALUE);

        const std::wstring leaf = L"moved_from_temp.txt";
        std::vector<uint8_t> rbuf(12 + leaf.size() * sizeof(wchar_t), 0);
        rbuf[0] = 1;  // ReplaceIfExists = TRUE
        std::memcpy(rbuf.data() + 4, &dir_h, sizeof(HANDLE));
        const uint32_t flen = static_cast<uint32_t>(leaf.size() * sizeof(wchar_t));
        std::memcpy(rbuf.data() + 8, &flen, 4);
        std::memcpy(rbuf.data() + 12, leaf.data(), flen);

        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt.set_info(src_h, &iosb, rbuf.data(), static_cast<ULONG>(rbuf.size()), 10);
        REQUIRE(NT_SUCCESS(st));
        ::CloseHandle(src_h);
        ::CloseHandle(dir_h);

        REQUIRE_FALSE(ExistsPhysical(temp_src));
        REQUIRE_FALSE(ExistsPhysical(sb.game_data / leaf));
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"Data" / leaf) == "FROM_TEMP_CASE1");
    }

    // Case 2a: Self-case-rename Data\existing.txt -> Data\EXISTING.TXT MUST NOT set whiteout!
    {
        REQUIRE(::MoveFileExW(
                    (sb.game_data / L"existing.txt").c_str(),
                    (sb.game_data / L"EXISTING.TXT").c_str(), MOVEFILE_REPLACE_EXISTING) == TRUE);
        HANDLE h = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        ::CloseHandle(h);
        REQUIRE(ReadBytesRaw(sb.game_data / L"existing.txt") == "LOWER_EXISTING");
    }

    // Case 2b: Data\existing.txt -> Data\renamed_b.txt copies to overwrite, whites out src, keeps physical src intact!
    {
        REQUIRE(::MoveFileExW(
                    (sb.game_data / L"existing.txt").c_str(),
                    (sb.game_data / L"renamed_b.txt").c_str(), MOVEFILE_REPLACE_EXISTING) == TRUE);
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"Data" / L"renamed_b.txt") == "LOWER_EXISTING");
        REQUIRE(ReadBytesRaw(sb.game_data / L"existing.txt") == "LOWER_EXISTING");
        REQUIRE_FALSE(ExistsPhysical(sb.game_data / L"renamed_b.txt"));

        HANDLE h_old = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h_old == INVALID_HANDLE_VALUE);
    }

    // Case 3: Data\FalloutNV.esm -> %TEMP%\backup_esm.bin
    {
        const auto dst_out = sb.root / L"backup_esm.bin";
        REQUIRE(::MoveFileExW(
                    (sb.game_data / L"FalloutNV.esm").c_str(), dst_out.c_str(),
                    MOVEFILE_REPLACE_EXISTING) == TRUE);
        REQUIRE(ReadBytesRaw(dst_out) == "ESM_ORIGINAL_CONTENT");
        REQUIRE(ReadBytesRaw(sb.game_data / L"FalloutNV.esm") == "ESM_ORIGINAL_CONTENT");

        HANDLE h_old = ::CreateFileW(
            (sb.game_data / L"FalloutNV.esm").c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h_old == INVALID_HANDLE_VALUE);
    }

    // ReplaceIfExists = FALSE against merged VFS lower mod layer -> collision!
    {
        const auto collider = sb.root / L"collider.txt";
        {
            ReentrancyGuard guard;
            WriteBytes(collider, "COLLIDER");
        }
        REQUIRE(::MoveFileExW(collider.c_str(), (sb.game_data / L"mod_only.esp").c_str(), 0) == FALSE);
        REQUIRE(ExistsPhysical(collider));
    }

    // Lower directory rename -> STATUS_ACCESS_DENIED
    {
        {
            ReentrancyGuard guard;
            std::error_code ec;
            std::filesystem::create_directories(sb.game_data / L"LowerSubDir", ec);
        }
        REQUIRE(::MoveFileExW(
                    (sb.game_data / L"LowerSubDir").c_str(),
                    (sb.game_data / L"LowerSubDirRenamed").c_str(), 0) == FALSE);
    }

    // Saves\Save9.fos.tmp -> Saves\Save9.fos passes directly and emits save.event(event_kind="renamed")
    {
        (void)DrainPendingSaveEvents();
        const auto tmp_save = sb.saves_dir / L"Save9.fos.tmp";
        const auto dst_save = sb.saves_dir / L"Save9.fos";
        HANDLE h = ::CreateFileW(
            tmp_save.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr, CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(h != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(h, "FO3SAVEGAME", 11, &w, nullptr);
        ::CloseHandle(h);
        REQUIRE(DrainPendingSaveEvents().empty());

        REQUIRE(::MoveFileExW(tmp_save.c_str(), dst_save.c_str(), MOVEFILE_REPLACE_EXISTING) == TRUE);
        REQUIRE(ExistsPhysical(dst_save));
        const auto evs = DrainPendingSaveEvents();
        REQUIRE(evs.size() == 1);
        REQUIRE(evs[0].event_kind == "renamed");
        REQUIRE(evs[0].source == "vfs_ntclose");
    }
}

TEST_CASE("B6: Case 4 OverwritePathState 3 branches + cross-volume ByteOffset=0 & safe dst rollback",
          "[b6_cross_volume_and_case4_detach]") {
    VfsTestSandbox sb(L"b6");
    NtApi nt;

    // Branch 1: same-volume overwrite\a -> overwrite\b with 2 open handles preserves open_count and migrates key
    {
        // Trigger CoW on existing.txt
        HANDLE hCow = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hCow != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(hCow, "OW_BRANCH1", 10, &w, nullptr);
        ::SetEndOfFile(hCow);
        ::CloseHandle(hCow);

        HANDLE hA = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        HANDLE hB = ::CreateFileW(
            (sb.game_data / L"existing.txt").c_str(), FILE_READ_DATA | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hA != INVALID_HANDLE_VALUE);
        REQUIRE(hB != INVALID_HANDLE_VALUE);
        REQUIRE(ActiveOverwritePathStateCount() == 1);

        const std::wstring dst_nt = ToNtPath(sb.game_data / L"branch1_moved.txt");
        std::vector<uint8_t> rbuf(12 + dst_nt.size() * sizeof(wchar_t), 0);
        const uint32_t flags = 0x1;  // FILE_RENAME_FLAG_REPLACE_IF_EXISTS
        std::memcpy(rbuf.data(), &flags, 4);
        const uint32_t flen = static_cast<uint32_t>(dst_nt.size() * sizeof(wchar_t));
        std::memcpy(rbuf.data() + 8, &flen, 4);
        std::memcpy(rbuf.data() + 12, dst_nt.data(), flen);

        IO_STATUS_BLOCK iosb{};
        REQUIRE(NT_SUCCESS(nt.set_info(hA, &iosb, rbuf.data(), static_cast<ULONG>(rbuf.size()), 65)));
        REQUIRE(ActiveOverwritePathStateCount() == 1);
        ::CloseHandle(hA);
        REQUIRE(ActiveOverwritePathStateCount() == 1);
        ::CloseHandle(hB);
        REQUIRE(ActiveOverwritePathStateCount() == 0);
        REQUIRE(ReadBytesRaw(sb.overwrite_dir / L"Data" / L"branch1_moved.txt") == "OW_BRANCH1");
        // Lower existing.txt must be whited out
        REQUIRE(::CreateFileW(
                    (sb.game_data / L"existing.txt").c_str(), GENERIC_READ, FILE_SHARE_READ,
                    nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr) == INVALID_HANDLE_VALUE);
    }

    // Branch 2: same-volume overwrite\a -> %TEMP%\detached.txt detaches slot and removes key from overwrite map
    {
        HANDLE hNew = ::CreateFileW(
            (sb.game_data / L"detach_me.txt").c_str(), GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hNew != INVALID_HANDLE_VALUE);
        DWORD w = 0;
        ::WriteFile(hNew, "DETACHED_DATA", 13, &w, nullptr);
        ::CloseHandle(hNew);

        const auto dst_temp = sb.root / L"detached_out.txt";
        REQUIRE(::MoveFileExW(
                    (sb.game_data / L"detach_me.txt").c_str(), dst_temp.c_str(),
                    MOVEFILE_REPLACE_EXISTING) == TRUE);
        REQUIRE(ActiveOverwritePathStateCount() == 0);
        REQUIRE(ReadBytesRaw(dst_temp) == "DETACHED_DATA");

        // Recreate detach_me.txt -> fresh OverwritePathState, deleting it must NOT touch detached_out.txt!
        HANDLE hRec = ::CreateFileW(
            (sb.game_data / L"detach_me.txt").c_str(), GENERIC_WRITE | DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, CREATE_ALWAYS,
            FILE_FLAG_DELETE_ON_CLOSE, nullptr);
        REQUIRE(hRec != INVALID_HANDLE_VALUE);
        ::CloseHandle(hRec);
        REQUIRE(ActiveOverwritePathStateCount() == 0);
        REQUIRE(ReadBytesRaw(dst_temp) == "DETACHED_DATA");
    }

    // Branch 3 (Review Focus #2): cross-volume STATUS_NOT_SAME_DEVICE + ByteOffset=0 + safe rollback of existing dst!
    {
        const auto preexisting_dst = sb.root / L"preexisting_dst.txt";
        {
            ReentrancyGuard guard;
            WriteBytes(preexisting_dst, "KEEP_ME_SAFE");
        }
        // CoW FalloutNV.esm into overwrite
        HANDLE hCow = ::CreateFileW(
            (sb.game_data / L"FalloutNV.esm").c_str(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hCow != INVALID_HANDLE_VALUE);
        ::CloseHandle(hCow);

        SetSimulateCrossVolumeRenameForTest(true);
        SetSimulateCrossVolumeSrcDeleteFailForTest(true);

        // Open overwrite FalloutNV.esm, seek to offset 10, attempt cross-volume rename with simulated src-delete failure
        HANDLE hSrc = ::CreateFileW(
            (sb.game_data / L"FalloutNV.esm").c_str(), DELETE | FILE_READ_DATA | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        REQUIRE(hSrc != INVALID_HANDLE_VALUE);
        REQUIRE(::SetFilePointer(hSrc, 10, nullptr, FILE_BEGIN) == 10);

        const std::wstring dst_nt = ToNtPath(preexisting_dst);
        std::vector<uint8_t> rbuf(12 + dst_nt.size() * sizeof(wchar_t), 0);
        rbuf[0] = 1;  // ReplaceIfExists = TRUE
        const uint32_t flen = static_cast<uint32_t>(dst_nt.size() * sizeof(wchar_t));
        std::memcpy(rbuf.data() + 8, &flen, 4);
        std::memcpy(rbuf.data() + 12, dst_nt.data(), flen);

        IO_STATUS_BLOCK iosb{};
        const NTSTATUS fail_st =
            nt.set_info(hSrc, &iosb, rbuf.data(), static_cast<ULONG>(rbuf.size()), 10);
        REQUIRE_FALSE(NT_SUCCESS(fail_st));
        // Pre-existing dst MUST NOT be deleted by rollback!
        REQUIRE(ExistsPhysical(preexisting_dst));

        // Now allow src deletion to succeed -> cross-volume copy reads from ByteOffset=0 (NOT offset 10!)
        SetSimulateCrossVolumeSrcDeleteFailForTest(false);
        const NTSTATUS ok_st =
            nt.set_info(hSrc, &iosb, rbuf.data(), static_cast<ULONG>(rbuf.size()), 10);
        REQUIRE(NT_SUCCESS(ok_st));
        ::CloseHandle(hSrc);

        SetSimulateCrossVolumeRenameForTest(false);
        REQUIRE(ActiveOverwritePathStateCount() == 0);
        REQUIRE(ReadBytesRaw(preexisting_dst) == "ESM_ORIGINAL_CONTENT");
        REQUIRE(ReadBytesRaw(sb.game_data / L"FalloutNV.esm") == "ESM_ORIGINAL_CONTENT");
        REQUIRE(::CreateFileW(
                    (sb.game_data / L"FalloutNV.esm").c_str(), GENERIC_READ, FILE_SHARE_READ,
                    nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr) == INVALID_HANDLE_VALUE);
    }
}
