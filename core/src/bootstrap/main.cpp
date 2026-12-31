#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <TlHelp32.h>
#include <shellapi.h>

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <iostream>
#include <nlohmann/json.hpp>
#include <string>
#include <vector>

#include "molo/session_handshake.hpp"
#include "molo/win32_raii.hpp"

namespace {

using molo::UniqueHandle;
using molo::Utf8ToWide;
using molo::WideToUtf8;

void EmitError(const std::string& msg) {
    const nlohmann::json out = {{"ok", false}, {"error", msg}};
    std::cout << out.dump() << "\n";
}

void EmitSuccess(DWORD pid, const std::string& mode) {
    const nlohmann::json out = {{"ok", true}, {"pid", pid}, {"mode", mode}};
    std::cout << out.dump() << "\n";
}

std::string LastErrorMsg(const std::string& prefix) {
    return prefix + " (Win32 error " + std::to_string(::GetLastError()) + ")";
}

bool InjectDll32(HANDLE process, const std::wstring& dll_path, std::string& out_err) {
    const size_t bytes = (dll_path.size() + 1) * sizeof(wchar_t);
    LPVOID remote_mem =
        ::VirtualAllocEx(process, nullptr, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (remote_mem == nullptr) {
        out_err = LastErrorMsg("VirtualAllocEx failed");
        return false;
    }

    auto cleanup = [&]() { ::VirtualFreeEx(process, remote_mem, 0, MEM_RELEASE); };

    SIZE_T written = 0;
    if (!::WriteProcessMemory(process, remote_mem, dll_path.c_str(), bytes, &written) ||
        written != bytes) {
        out_err = LastErrorMsg("WriteProcessMemory failed");
        cleanup();
        return false;
    }

    HMODULE k32 = ::GetModuleHandleW(L"kernel32.dll");
    auto load_lib = reinterpret_cast<LPTHREAD_START_ROUTINE>(
        k32 != nullptr ? ::GetProcAddress(k32, "LoadLibraryW") : nullptr);
    if (load_lib == nullptr) {
        out_err = LastErrorMsg("GetProcAddress(LoadLibraryW) failed");
        cleanup();
        return false;
    }

    UniqueHandle remote_thread(
        ::CreateRemoteThread(process, nullptr, 0, load_lib, remote_mem, 0, nullptr));
    if (!remote_thread) {
        out_err = LastErrorMsg("CreateRemoteThread failed");
        cleanup();
        return false;
    }

    const DWORD wait_rc = ::WaitForSingleObject(remote_thread.Get(), 15000);
    if (wait_rc != WAIT_OBJECT_0) {
        // Do NOT call VirtualFreeEx on timeout: remote LoadLibraryW thread may still be reading
        // remote_mem; leaking a small path buffer is safer than crashing the target game process.
        out_err = "Timed out waiting for remote LoadLibraryW thread";
        return false;
    }

    DWORD remote_module = 0;
    ::GetExitCodeThread(remote_thread.Get(), &remote_module);
    cleanup();
    if (remote_module == 0) {
        out_err = "Remote LoadLibraryW returned NULL for MoLo.Core.dll";
        return false;
    }
    return true;
}

std::string QueryProcessPathUtf8(DWORD pid) {
    UniqueHandle proc(::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid));
    if (!proc) {
        return {};
    }
    std::wstring buf(MAX_PATH, L'\0');
    for (;;) {
        DWORD size = static_cast<DWORD>(buf.size());
        if (::QueryFullProcessImageNameW(proc.Get(), 0, buf.data(), &size)) {
            buf.resize(size);
            return WideToUtf8(buf);
        }
        if (::GetLastError() != ERROR_INSUFFICIENT_BUFFER || buf.size() >= 32768) {
            return {};
        }
        buf.resize(buf.size() * 2);
    }
}

DWORD FindProcessByExactPath(const std::string& expected_exe_utf8) {
    UniqueHandle snap(::CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    if (!snap) {
        return 0;
    }
    PROCESSENTRY32W pe{};
    pe.dwSize = sizeof(pe);
    if (!::Process32FirstW(snap.Get(), &pe)) {
        return 0;
    }
    do {
        const std::string path = QueryProcessPathUtf8(pe.th32ProcessID);
        if (!path.empty() && molo::PathsEqualCaseInsensitiveUtf8(path, expected_exe_utf8)) {
            return pe.th32ProcessID;
        }
    } while (::Process32NextW(snap.Get(), &pe));
    return 0;
}

int RunDirect(
    const std::wstring& exe,
    const std::wstring& workdir,
    const std::wstring& dll,
    const std::wstring& steam_appid) {
    if (!steam_appid.empty()) {
        ::SetEnvironmentVariableW(L"SteamAppId", steam_appid.c_str());
        ::SetEnvironmentVariableW(L"SteamGameId", steam_appid.c_str());
    }

    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    const wchar_t* wd_ptr = workdir.empty() ? nullptr : workdir.c_str();
    if (!::CreateProcessW(
            exe.c_str(), nullptr, nullptr, nullptr, FALSE, CREATE_SUSPENDED, nullptr, wd_ptr, &si,
            &pi)) {
        EmitError(LastErrorMsg("CreateProcessW failed"));
        return 1;
    }

    UniqueHandle proc(pi.hProcess);
    UniqueHandle thread(pi.hThread);

    std::string err;
    if (!InjectDll32(proc.Get(), dll, err)) {
        ::TerminateProcess(proc.Get(), 1);
        EmitError(err);
        return 1;
    }

    if (::ResumeThread(thread.Get()) == static_cast<DWORD>(-1)) {
        ::TerminateProcess(proc.Get(), 1);
        EmitError(LastErrorMsg("ResumeThread failed"));
        return 1;
    }

    EmitSuccess(pi.dwProcessId, "direct");
    return 0;
}

int RunSteamAttach(
    const std::wstring& appid,
    const std::string& expected_exe_utf8,
    const std::wstring& dll,
    uint32_t timeout_ms) {
    if (appid.empty()) {
        EmitError("Missing --appid for steam-attach mode");
        return 2;
    }
    const std::wstring uri = L"steam://rungameid/" + appid;
    const auto shell_rc = reinterpret_cast<intptr_t>(
        ::ShellExecuteW(nullptr, L"open", uri.c_str(), nullptr, nullptr, SW_SHOWNORMAL));
    if (shell_rc <= 32) {
        EmitError("ShellExecuteW failed to launch " + WideToUtf8(uri));
        return 1;
    }

    const auto deadline =
        std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
    DWORD pid = 0;
    while (std::chrono::steady_clock::now() < deadline) {
        pid = FindProcessByExactPath(expected_exe_utf8);
        if (pid != 0) {
            break;
        }
        ::Sleep(200);
    }
    if (pid == 0) {
        EmitError("Timed out waiting for Steam to spawn FalloutNV.exe");
        return 1;
    }

    UniqueHandle proc(::OpenProcess(
        PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION |
            PROCESS_VM_WRITE | PROCESS_VM_READ,
        FALSE, pid));
    if (!proc) {
        EmitError(LastErrorMsg("OpenProcess failed for Steam-launched FalloutNV.exe"));
        return 1;
    }

    std::string err;
    if (!InjectDll32(proc.Get(), dll, err)) {
        EmitError(err);
        return 1;
    }

    EmitSuccess(pid, "steam-attach");
    return 0;
}

}  // namespace

int main() {
    int argc = 0;
    LPWSTR* argv = ::CommandLineToArgvW(::GetCommandLineW(), &argc);
    if (argv == nullptr) {
        EmitError("CommandLineToArgvW failed");
        return 2;
    }

    std::wstring mode;
    std::wstring exe;
    std::wstring workdir;
    std::wstring dll;
    std::wstring appid;
    uint32_t timeout_ms = 25000;

    for (int i = 1; i < argc; i += 2) {
        if (i + 1 >= argc) {
            const std::wstring dangling = argv[i];
            ::LocalFree(argv);
            EmitError("Missing value for argument: " + WideToUtf8(dangling));
            return 2;
        }
        const std::wstring flag = argv[i];
        const std::wstring val = argv[i + 1];
        if (flag == L"--mode") {
            mode = val;
        } else if (flag == L"--exe") {
            exe = val;
        } else if (flag == L"--workdir") {
            workdir = val;
        } else if (flag == L"--dll") {
            dll = val;
        } else if (flag == L"--steam-appid" || flag == L"--appid") {
            appid = val;
        } else if (flag == L"--timeout-ms") {
            wchar_t* end_ptr = nullptr;
            const unsigned long parsed = std::wcstoul(val.c_str(), &end_ptr, 10);
            if (end_ptr == val.c_str() || *end_ptr != L'\0' || parsed == 0 || parsed > 300000) {
                ::LocalFree(argv);
                EmitError("Invalid --timeout-ms value: " + WideToUtf8(val));
                return 2;
            }
            timeout_ms = static_cast<uint32_t>(parsed);
        } else {
            ::LocalFree(argv);
            EmitError("Unknown argument: " + WideToUtf8(flag));
            return 2;
        }
    }
    ::LocalFree(argv);

    if (exe.empty() || dll.empty()) {
        EmitError("Missing required arguments --exe and --dll");
        return 2;
    }

    if (mode == L"direct") {
        return RunDirect(exe, workdir, dll, appid);
    }
    if (mode == L"steam-attach") {
        return RunSteamAttach(appid, WideToUtf8(exe), dll, timeout_ms);
    }

    EmitError("Unsupported --mode: " + WideToUtf8(mode));
    return 2;
}
