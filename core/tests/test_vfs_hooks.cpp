#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <winternl.h>

#include <cstring>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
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
using NtCloseFn = NTSTATUS(NTAPI*)(HANDLE);

struct NtApi {
    NtCreateFileFn create_file = nullptr;
    NtOpenFileFn open_file = nullptr;
    NtQueryAttributesFileFn query_attrs = nullptr;
    NtQueryFullAttributesFileFn query_full_attrs = nullptr;
    NtCloseFn close = nullptr;

    NtApi() {
        HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
        create_file = reinterpret_cast<NtCreateFileFn>(::GetProcAddress(ntdll, "NtCreateFile"));
        open_file = reinterpret_cast<NtOpenFileFn>(::GetProcAddress(ntdll, "NtOpenFile"));
        query_attrs =
            reinterpret_cast<NtQueryAttributesFileFn>(::GetProcAddress(ntdll, "NtQueryAttributesFile"));
        query_full_attrs = reinterpret_cast<NtQueryFullAttributesFileFn>(
            ::GetProcAddress(ntdll, "NtQueryFullAttributesFile"));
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
