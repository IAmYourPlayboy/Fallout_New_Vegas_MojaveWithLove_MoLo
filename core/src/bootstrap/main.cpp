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
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <nlohmann/json.hpp>
#include <sstream>
#include <string>
#include <vector>

#include "molo/dump_watcher.hpp"
#include "molo/phase1_shared.hpp"
#include "molo/session_handshake.hpp"
#include "molo/win32_raii.hpp"

namespace {

using molo::UniqueHandle;
using molo::Utf8ToWide;
using molo::WideToUtf8;

void EmitError(const std::string& msg) {
    const nlohmann::json out = {{"ok", false}, {"error", msg}};
    std::cout << out.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace) << "\n"
              << std::flush;
}

void EmitSuccess(DWORD pid, const std::string& mode) {
    const nlohmann::json out = {{"ok", true}, {"pid", pid}, {"mode", mode}};
    std::cout << out.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace) << "\n"
              << std::flush;
}

std::string LastErrorMsg(const std::string& prefix) {
    return prefix + " (Win32 error " + std::to_string(::GetLastError()) + ")";
}

std::wstring GetSelfExePath() {
    std::wstring buf(MAX_PATH, L'\0');
    for (;;) {
        const DWORD len = ::GetModuleFileNameW(nullptr, buf.data(), static_cast<DWORD>(buf.size()));
        if (len == 0) {
            return {};
        }
        if (len < buf.size() - 1) {
            buf.resize(len);
            return buf;
        }
        buf.resize(buf.size() * 2);
    }
}

std::wstring GetEnvW(const wchar_t* name) {
    const DWORD needed = ::GetEnvironmentVariableW(name, nullptr, 0);
    if (needed == 0) {
        return {};
    }
    std::wstring buf(needed, L'\0');
    const DWORD written = ::GetEnvironmentVariableW(name, buf.data(), needed);
    if (written == 0 || written >= needed) {
        return {};
    }
    buf.resize(written);
    return buf;
}

/// Builds an explicit UTF-16 `lpEnvironment` block (`CREATE_UNICODE_ENVIRONMENT`),
/// applying `overrides` and stripping any variable names in `removals`.
std::vector<wchar_t> BuildChildEnvironment(
    const std::vector<std::pair<std::wstring, std::wstring>>& overrides,
    const std::vector<std::wstring>& removals) {
    struct CaseInsensitiveLess {
        bool operator()(const std::wstring& a, const std::wstring& b) const noexcept {
            return ::CompareStringOrdinal(
                       a.c_str(), static_cast<int>(a.size()), b.c_str(),
                       static_cast<int>(b.size()), TRUE) == CSTR_LESS_THAN;
        }
    };

    std::map<std::wstring, std::wstring, CaseInsensitiveLess> env_map;
    LPWCH raw = ::GetEnvironmentStringsW();
    if (raw != nullptr) {
        const wchar_t* cur = raw;
        while (*cur != L'\0') {
            const size_t len = std::wcslen(cur);
            const std::wstring_view entry(cur, len);
            // Skip drive-relative "=C:=..." entries only when splitting; preserve them verbatim
            const size_t eq = entry.find(L'=', entry.starts_with(L'=') ? 1 : 0);
            if (eq != std::wstring_view::npos) {
                env_map[std::wstring(entry.substr(0, eq))] = std::wstring(entry.substr(eq + 1));
            }
            cur += len + 1;
        }
        ::FreeEnvironmentStringsW(raw);
    }

    for (const auto& rem : removals) {
        env_map.erase(rem);
    }
    for (const auto& [k, v] : overrides) {
        env_map[k] = v;
    }

    std::vector<wchar_t> block;
    for (const auto& [k, v] : env_map) {
        block.insert(block.end(), k.begin(), k.end());
        block.push_back(L'=');
        block.insert(block.end(), v.begin(), v.end());
        block.push_back(L'\0');
    }
    block.push_back(L'\0');
    return block;
}

bool SpawnWithHandleWhitelist(
    const wchar_t* app_name,
    std::wstring& cmd_line,
    const wchar_t* workdir,
    DWORD creation_flags,
    std::vector<wchar_t>& env_block,
    std::vector<HANDLE>& handle_list,
    PROCESS_INFORMATION& out_pi,
    std::string& out_err) {
    SIZE_T attr_size = 0;
    ::InitializeProcThreadAttributeList(nullptr, 1, 0, &attr_size);
    if (attr_size == 0) {
        out_err = LastErrorMsg("InitializeProcThreadAttributeList(size) failed");
        return false;
    }
    std::vector<uint8_t> attr_buf(attr_size);
    auto* attr_list = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(attr_buf.data());
    if (!::InitializeProcThreadAttributeList(attr_list, 1, 0, &attr_size)) {
        out_err = LastErrorMsg("InitializeProcThreadAttributeList failed");
        return false;
    }

    if (!::UpdateProcThreadAttribute(
            attr_list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handle_list.data(),
            handle_list.size() * sizeof(HANDLE), nullptr, nullptr)) {
        out_err = LastErrorMsg("UpdateProcThreadAttribute(HANDLE_LIST) failed");
        ::DeleteProcThreadAttributeList(attr_list);
        return false;
    }

    STARTUPINFOEXW si{};
    si.StartupInfo.cb = sizeof(STARTUPINFOEXW);
    si.lpAttributeList = attr_list;

    const BOOL ok = ::CreateProcessW(
        app_name, cmd_line.empty() ? nullptr : cmd_line.data(), nullptr, nullptr, TRUE,
        creation_flags | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
        env_block.data(), workdir, &si.StartupInfo, &out_pi);
    const DWORD last_err = ::GetLastError();
    ::DeleteProcThreadAttributeList(attr_list);

    if (!ok) {
        out_err = "CreateProcessW failed (Win32 error " + std::to_string(last_err) + ")";
        return false;
    }
    return true;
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

std::wstring QuoteArg(const std::wstring& s) {
    return L"\"" + s + L"\"";
}

int RunDirect(
    const std::wstring& exe,
    const std::wstring& workdir,
    const std::wstring& dll,
    const std::wstring& steam_appid) {
    SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.bInheritHandle = TRUE;

    UniqueHandle h_phase1_done(::CreateEventW(&sa, TRUE, FALSE, nullptr));
    UniqueHandle h_shared_mem(::CreateFileMappingW(
        INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0,
        static_cast<DWORD>(molo::kSharedMemBytes), nullptr));
    UniqueHandle h_crash_req(::CreateEventW(&sa, FALSE, FALSE, nullptr));
    UniqueHandle h_crash_done(::CreateEventW(&sa, FALSE, FALSE, nullptr));

    if (!h_phase1_done || !h_shared_mem || !h_crash_req || !h_crash_done) {
        EmitError(LastErrorMsg("Failed to create Phase 1 inheritable IPC objects"));
        return 1;
    }

    auto* shm_view = static_cast<uint8_t*>(
        ::MapViewOfFile(h_shared_mem.Get(), FILE_MAP_ALL_ACCESS, 0, 0, molo::kSharedMemBytes));
    if (shm_view == nullptr) {
        EmitError(LastErrorMsg("MapViewOfFile failed for Phase 1 shared memory"));
        return 1;
    }
    std::memset(shm_view, 0, molo::kSharedMemBytes);
    auto* phase1 = reinterpret_cast<molo::Phase1State*>(shm_view);
    phase1->struct_size = sizeof(molo::Phase1State);
    phase1->status = static_cast<uint32_t>(molo::Phase1Status::Pending);

    const auto handle_to_wstr = [](HANDLE h) {
        return std::to_wstring(reinterpret_cast<uintptr_t>(h));
    };
    const std::wstring init_handles_val = handle_to_wstr(h_phase1_done.Get()) + L"," +
                                          handle_to_wstr(h_shared_mem.Get()) + L"," +
                                          handle_to_wstr(h_crash_req.Get()) + L"," +
                                          handle_to_wstr(h_crash_done.Get());

    std::vector<std::pair<std::wstring, std::wstring>> game_overrides;
    game_overrides.emplace_back(L"MOLO_INIT_HANDLES", init_handles_val);
    if (!steam_appid.empty()) {
        game_overrides.emplace_back(L"SteamAppId", steam_appid);
        game_overrides.emplace_back(L"SteamGameId", steam_appid);
    }
    auto game_env = BuildChildEnvironment(game_overrides, {});
    std::vector<HANDLE> game_handles = {
        h_phase1_done.Get(),
        h_shared_mem.Get(),
        h_crash_req.Get(),
        h_crash_done.Get(),
    };

    PROCESS_INFORMATION pi{};
    std::wstring empty_cmd;
    std::string err;
    const wchar_t* wd_ptr = workdir.empty() ? nullptr : workdir.c_str();
    if (!SpawnWithHandleWhitelist(
            exe.c_str(), empty_cmd, wd_ptr, CREATE_SUSPENDED, game_env, game_handles, pi, err)) {
        ::UnmapViewOfFile(shm_view);
        EmitError(err);
        return 1;
    }

    UniqueHandle proc(pi.hProcess);
    UniqueHandle thread(pi.hThread);
    phase1->expected_pid = pi.dwProcessId;

    // Spawn out-of-process 32-bit dump-watcher with strict CLI handle whitelist & NO MOLO_INIT_HANDLES env
    const std::wstring self_exe = GetSelfExePath();
    HANDLE h_game_inheritable = nullptr;
    if (!self_exe.empty() &&
        ::DuplicateHandle(
            ::GetCurrentProcess(), proc.Get(), ::GetCurrentProcess(), &h_game_inheritable,
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | SYNCHRONIZE, TRUE, 0)) {
        UniqueHandle game_inh_guard(h_game_inheritable);
        std::wstring data_dir = GetEnvW(L"MOLO_DATA_DIR");
        if (data_dir.empty()) {
            const std::wstring local = GetEnvW(L"LOCALAPPDATA");
            if (!local.empty()) {
                data_dir = local + L"\\MojaveWithLove";
            }
        }
        const std::wstring dump_dir = data_dir.empty() ? L"." : (data_dir + L"\\dumps");
        std::wstring watcher_cmd =
            QuoteArg(self_exe) + L" --mode dump-watcher --target-pid " +
            std::to_wstring(pi.dwProcessId) + L" --shm-handle " +
            handle_to_wstr(h_shared_mem.Get()) + L" --req-event " +
            handle_to_wstr(h_crash_req.Get()) + L" --done-event " +
            handle_to_wstr(h_crash_done.Get()) + L" --game-handle " +
            handle_to_wstr(h_game_inheritable) + L" --dump-dir " + QuoteArg(dump_dir);

        auto watcher_env = BuildChildEnvironment({}, {L"MOLO_INIT_HANDLES"});
        std::vector<HANDLE> watcher_handles = {
            h_shared_mem.Get(),
            h_crash_req.Get(),
            h_crash_done.Get(),
            h_game_inheritable,
        };
        PROCESS_INFORMATION watcher_pi{};
        std::string werr;
        if (SpawnWithHandleWhitelist(
                self_exe.c_str(), watcher_cmd, nullptr, CREATE_NO_WINDOW, watcher_env,
                watcher_handles, watcher_pi, werr)) {
            UniqueHandle watcher_proc(watcher_pi.hProcess);
            UniqueHandle watcher_thread(watcher_pi.hThread);
            phase1->watcher_pid = watcher_pi.dwProcessId;
            HANDLE h_watcher_in_game = nullptr;
            if (::DuplicateHandle(
                    ::GetCurrentProcess(), watcher_proc.Get(), proc.Get(), &h_watcher_in_game,
                    SYNCHRONIZE, FALSE, 0)) {
                phase1->watcher_process_handle = reinterpret_cast<uintptr_t>(h_watcher_in_game);
            }
        }
    }

    if (!InjectDll32(proc.Get(), dll, err)) {
        ::TerminateProcess(proc.Get(), 1);
        ::UnmapViewOfFile(shm_view);
        EmitError(err);
        return 1;
    }

    // Synchronous Phase 1 barrier BEFORE ResumeThread (0 races with WinMain!)
    HANDLE waits[2] = {h_phase1_done.Get(), proc.Get()};
    const DWORD wait_rc = ::WaitForMultipleObjects(2, waits, FALSE, 10000);
    if (wait_rc != WAIT_OBJECT_0) {
        ::TerminateProcess(proc.Get(), 1);
        ::UnmapViewOfFile(shm_view);
        EmitError(wait_rc == WAIT_TIMEOUT ? "Timed out waiting for Phase 1 barrier (10s)"
                                          : "Target process exited before completing Phase 1");
        return 1;
    }

    const auto p1_status = static_cast<molo::Phase1Status>(phase1->status);
    if (p1_status == molo::Phase1Status::FatalError) {
        const std::string p1_err = phase1->error_utf8[0] != '\0' ? std::string(phase1->error_utf8)
                                                                 : "Phase 1 reported FatalError";
        ::TerminateProcess(proc.Get(), 1);
        ::UnmapViewOfFile(shm_view);
        EmitError(p1_err);
        return 1;
    }

    ::UnmapViewOfFile(shm_view);

    if (::ResumeThread(thread.Get()) == static_cast<DWORD>(-1)) {
        ::TerminateProcess(proc.Get(), 1);
        EmitError(LastErrorMsg("ResumeThread failed"));
        return 1;
    }

    EmitSuccess(pi.dwProcessId, "direct");
    return 0;
}

int RunAttachPid(DWORD pid, const std::string& expected_exe_utf8, const std::wstring& dll) {
    if (pid == 0) {
        EmitError("Missing or invalid --pid for attach-pid mode");
        return 2;
    }
    const std::string actual_exe = QueryProcessPathUtf8(pid);
    if (actual_exe.empty() || !molo::PathsEqualCaseInsensitiveUtf8(actual_exe, expected_exe_utf8)) {
        EmitError("Target PID image path mismatch for attach-pid");
        return 1;
    }

    UniqueHandle proc(::OpenProcess(
        PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION |
            PROCESS_VM_WRITE | PROCESS_VM_READ,
        FALSE, pid));
    if (!proc) {
        EmitError(LastErrorMsg("OpenProcess failed for attach-pid"));
        return 1;
    }

    std::string err;
    if (!InjectDll32(proc.Get(), dll, err)) {
        EmitError(err);
        return 1;
    }
    EmitSuccess(pid, "relaunch-attach");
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

    // If active-session.json specifies named crash mailbox, spawn dump-watcher and write
    // Phase1State.expected_pid + watcher_pid BEFORE InjectDll32!
    const std::wstring data_dir = GetEnvW(L"MOLO_DATA_DIR");
    if (!data_dir.empty()) {
        const auto hs_path =
            std::filesystem::path(data_dir) / L"runtime" / L"active-session.json";
        std::ifstream hs_file(hs_path, std::ios::binary);
        if (hs_file) {
            std::ostringstream ss;
            ss << hs_file.rdbuf();
            auto parsed = molo::ParseSessionHandshakeJson(ss.str());
            if (parsed.Ok() && !parsed.value->crash_shm_name.empty()) {
                const std::wstring self_exe = GetSelfExePath();
                const std::wstring dump_dir = data_dir + L"\\dumps";
                std::wstring cmd = QuoteArg(self_exe) + L" --mode dump-watcher --target-pid " +
                                   std::to_wstring(pid) + L" --shm-name " +
                                   QuoteArg(Utf8ToWide(parsed.value->crash_shm_name)) +
                                   L" --req-name " +
                                   QuoteArg(Utf8ToWide(parsed.value->crash_req_event)) +
                                   L" --done-name " +
                                   QuoteArg(Utf8ToWide(parsed.value->crash_done_event)) +
                                   L" --dump-dir " + QuoteArg(dump_dir);
                SECURITY_ATTRIBUTES pipe_sa{sizeof(pipe_sa), nullptr, TRUE};
                HANDLE rd = nullptr;
                HANDLE wr = nullptr;
                if (::CreatePipe(&rd, &wr, &pipe_sa, 0)) {
                    ::SetHandleInformation(rd, HANDLE_FLAG_INHERIT, 0);
                    // IMPORTANT #7 fix: use STARTUPINFOEXW + PROC_THREAD_ATTRIBUTE_HANDLE_LIST (0 leaked handles!)
                    SIZE_T attr_size = 0;
                    ::InitializeProcThreadAttributeList(nullptr, 1, 0, &attr_size);
                    std::vector<uint8_t> attr_buf(attr_size);
                    auto* attr_list = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(attr_buf.data());
                    HANDLE allow_handles[1] = {wr};
                    bool list_ok =
                        ::InitializeProcThreadAttributeList(attr_list, 1, 0, &attr_size) != FALSE &&
                        ::UpdateProcThreadAttribute(
                            attr_list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, allow_handles,
                            sizeof(allow_handles), nullptr, nullptr) != FALSE;

                    STARTUPINFOEXW wsi{};
                    wsi.StartupInfo.cb = sizeof(wsi);
                    wsi.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                    wsi.StartupInfo.hStdOutput = wr;
                    wsi.StartupInfo.hStdError = wr;
                    wsi.lpAttributeList = list_ok ? attr_list : nullptr;
                    PROCESS_INFORMATION wpi{};
                    const DWORD flags =
                        CREATE_NO_WINDOW | (list_ok ? EXTENDED_STARTUPINFO_PRESENT : 0U);
                    const BOOL spawned = ::CreateProcessW(
                        self_exe.c_str(), cmd.data(), nullptr, nullptr, TRUE, flags,
                        nullptr, nullptr, &wsi.StartupInfo, &wpi);
                    if (list_ok) {
                        ::DeleteProcThreadAttributeList(attr_list);
                    }
                    ::CloseHandle(wr);
                    if (spawned) {
                        // Read complete readiness JSON line until '\n' and verify {"ok":true}
                        std::string ready_line;
                        char ch = 0;
                        DWORD got = 0;
                        while (ready_line.size() < 512 &&
                               ::ReadFile(rd, &ch, 1, &got, nullptr) != FALSE && got == 1) {
                            if (ch == '\n') {
                                break;
                            }
                            ready_line.push_back(ch);
                        }
                        ::CloseHandle(rd);
                        ::CloseHandle(wpi.hThread);
                        ::CloseHandle(wpi.hProcess);

                        if (ready_line.find("\"ok\":true") != std::string::npos) {
                            const std::wstring wshm = Utf8ToWide(parsed.value->crash_shm_name);
                            UniqueHandle h_shm(
                                ::OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, wshm.c_str()));
                            if (h_shm) {
                                auto* view = static_cast<molo::Phase1State*>(::MapViewOfFile(
                                    h_shm.Get(), FILE_MAP_ALL_ACCESS, 0, 0, molo::kSharedMemBytes));
                                if (view != nullptr) {
                                    view->struct_size = sizeof(molo::Phase1State);
                                    view->expected_pid = pid;
                                    view->watcher_pid = wpi.dwProcessId;
                                    ::UnmapViewOfFile(view);
                                }
                            }
                        }
                    } else {
                        ::CloseHandle(rd);
                    }
                }
            }
        }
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
    std::wstring shm_name;
    std::wstring req_name;
    std::wstring done_name;
    std::wstring dump_dir;
    DWORD target_pid = 0;
    HANDLE shm_handle = nullptr;
    HANDLE req_event = nullptr;
    HANDLE done_event = nullptr;
    HANDLE game_handle = nullptr;
    uint32_t timeout_ms = 25000;

    const auto parse_uptr = [](const std::wstring& s) -> uintptr_t {
        wchar_t* end_ptr = nullptr;
        return static_cast<uintptr_t>(std::wcstoull(s.c_str(), &end_ptr, 10));
    };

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
        } else if (flag == L"--pid" || flag == L"--target-pid") {
            target_pid = static_cast<DWORD>(parse_uptr(val));
        } else if (flag == L"--shm-handle") {
            shm_handle = reinterpret_cast<HANDLE>(parse_uptr(val));
        } else if (flag == L"--req-event") {
            req_event = reinterpret_cast<HANDLE>(parse_uptr(val));
        } else if (flag == L"--done-event") {
            done_event = reinterpret_cast<HANDLE>(parse_uptr(val));
        } else if (flag == L"--game-handle") {
            game_handle = reinterpret_cast<HANDLE>(parse_uptr(val));
        } else if (flag == L"--shm-name") {
            shm_name = val;
        } else if (flag == L"--req-name") {
            req_name = val;
        } else if (flag == L"--done-name") {
            done_name = val;
        } else if (flag == L"--dump-dir") {
            dump_dir = val;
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

    if (mode == L"dump-watcher") {
        molo::DumpWatcherArgs wargs{};
        wargs.target_pid = target_pid;
        wargs.shm_handle = shm_handle;
        wargs.req_event = req_event;
        wargs.done_event = done_event;
        wargs.game_handle = game_handle;
        wargs.shm_name = shm_name;
        wargs.req_name = req_name;
        wargs.done_name = done_name;
        wargs.dump_dir = dump_dir;
        return molo::RunDumpWatcherMode(wargs);
    }

    if (exe.empty() || dll.empty()) {
        EmitError("Missing required arguments --exe and --dll");
        return 2;
    }

    if (mode == L"direct") {
        return RunDirect(exe, workdir, dll, appid);
    }
    if (mode == L"attach-pid") {
        return RunAttachPid(target_pid, WideToUtf8(exe), dll);
    }
    if (mode == L"steam-attach") {
        return RunSteamAttach(appid, WideToUtf8(exe), dll, timeout_ms);
    }

    EmitError("Unsupported --mode: " + WideToUtf8(mode));
    return 2;
}
