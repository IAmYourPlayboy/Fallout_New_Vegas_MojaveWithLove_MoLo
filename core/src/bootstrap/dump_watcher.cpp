#include "molo/dump_watcher.hpp"

#include <DbgHelp.h>
#include <sddl.h>

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <nlohmann/json.hpp>
#include <string>
#include <vector>

#include "molo/phase1_shared.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

namespace {

using MiniDumpWriteDumpFn = BOOL(WINAPI*)(
    HANDLE hProcess,
    DWORD ProcessId,
    HANDLE hFile,
    MINIDUMP_TYPE DumpType,
    PMINIDUMP_EXCEPTION_INFORMATION ExceptionParam,
    PMINIDUMP_USER_STREAM_INFORMATION UserStreamParam,
    PMINIDUMP_CALLBACK_INFORMATION CallbackParam);

void EmitWatcherJson(bool ok, DWORD pid, const std::string& err) {
    nlohmann::json j = ok ? nlohmann::json{{"ok", true}, {"pid", pid}, {"mode", "dump-watcher"}}
                          : nlohmann::json{{"ok", false}, {"error", err}};
    std::cout << j.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace) << "\n"
              << std::flush;
}

/// Builds an explicit user-SID DACL (`D:(A;;GA;;;<USER_SID>)`) for named IPC objects.
bool BuildCurrentUserSecurityDescriptor(PSECURITY_DESCRIPTOR* out_sd) {
    *out_sd = nullptr;
    HANDLE token = nullptr;
    if (!::OpenProcessToken(::GetCurrentProcess(), TOKEN_QUERY, &token)) {
        return false;
    }
    UniqueHandle token_guard(token);

    DWORD needed = 0;
    ::GetTokenInformation(token, TokenUser, nullptr, 0, &needed);
    if (needed == 0) {
        return false;
    }
    std::vector<uint8_t> buf(needed);
    if (!::GetTokenInformation(token, TokenUser, buf.data(), needed, &needed)) {
        return false;
    }
    const auto* tu = reinterpret_cast<const TOKEN_USER*>(buf.data());
    LPWSTR sid_str = nullptr;
    if (!::ConvertSidToStringSidW(tu->User.Sid, &sid_str) || sid_str == nullptr) {
        return false;
    }
    const std::wstring sddl = std::wstring(L"D:(A;;GA;;;") + sid_str + L")";
    ::LocalFree(sid_str);

    return ::ConvertStringSecurityDescriptorToSecurityDescriptorW(
               sddl.c_str(), SDDL_REVISION_1, out_sd, nullptr) != FALSE;
}

MiniDumpWriteDumpFn LoadSystemMiniDumpWriteDump() noexcept {
    static HMODULE mod =
        ::LoadLibraryExW(L"dbghelp.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (mod == nullptr) {
        return nullptr;
    }
    return reinterpret_cast<MiniDumpWriteDumpFn>(::GetProcAddress(mod, "MiniDumpWriteDump"));
}

}  // namespace

int RunDumpWatcherMode(const DumpWatcherArgs& args) {
    // Strip inherit flags immediately on any inherited handles
    const HANDLE inherited[4] = {
        args.shm_handle,
        args.req_event,
        args.done_event,
        args.game_handle,
    };
    for (HANDLE h : inherited) {
        if (h != nullptr && h != INVALID_HANDLE_VALUE) {
            ::SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
        }
    }

    UniqueHandle owned_shm;
    UniqueHandle owned_req;
    UniqueHandle owned_done;
    UniqueHandle owned_game;

    HANDLE h_shm = args.shm_handle;
    HANDLE h_req = args.req_event;
    HANDLE h_done = args.done_event;
    HANDLE h_game = args.game_handle;

    const bool named_mode = (h_shm == nullptr && !args.shm_name.empty());
    if (named_mode) {
        PSECURITY_DESCRIPTOR sd = nullptr;
        if (!BuildCurrentUserSecurityDescriptor(&sd)) {
            EmitWatcherJson(false, 0, "Failed to construct user-SID DACL for dump-watcher");
            return 1;
        }
        SECURITY_ATTRIBUTES sa{};
        sa.nLength = sizeof(sa);
        sa.lpSecurityDescriptor = sd;
        sa.bInheritHandle = FALSE;

        owned_shm.Reset(::CreateFileMappingW(
            INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, static_cast<DWORD>(kSharedMemBytes),
            args.shm_name.c_str()));
        const DWORD shm_err = ::GetLastError();
        if (!owned_shm || shm_err == ERROR_ALREADY_EXISTS) {
            ::LocalFree(sd);
            EmitWatcherJson(false, 0, "Named CrashMailbox creation failed or already exists");
            return 1;
        }

        owned_req.Reset(::CreateEventW(&sa, FALSE, FALSE, args.req_name.c_str()));
        const DWORD req_err = ::GetLastError();
        if (!owned_req || req_err == ERROR_ALREADY_EXISTS) {
            ::LocalFree(sd);
            EmitWatcherJson(false, 0, "Named crash_req_event creation failed or already exists");
            return 1;
        }

        owned_done.Reset(::CreateEventW(&sa, FALSE, FALSE, args.done_name.c_str()));
        const DWORD done_err = ::GetLastError();
        ::LocalFree(sd);
        if (!owned_done || done_err == ERROR_ALREADY_EXISTS) {
            EmitWatcherJson(false, 0, "Named crash_done_event creation failed or already exists");
            return 1;
        }

        h_shm = owned_shm.Get();
        h_req = owned_req.Get();
        h_done = owned_done.Get();
    }

    if (h_shm == nullptr || h_req == nullptr || h_done == nullptr) {
        if (named_mode) {
            EmitWatcherJson(false, 0, "Missing CrashMailbox handles");
        }
        return 1;
    }

    auto* layout = static_cast<SharedMemoryLayout*>(
        ::MapViewOfFile(h_shm, FILE_MAP_ALL_ACCESS, 0, 0, kSharedMemBytes));
    if (layout == nullptr) {
        if (named_mode) {
            EmitWatcherJson(false, 0, "MapViewOfFile failed in dump-watcher");
        }
        return 1;
    }
    if (named_mode) {
        std::memset(layout, 0, kSharedMemBytes);
        layout->phase1.struct_size = sizeof(Phase1State);
    }

    if (h_game == nullptr && args.target_pid != 0) {
        owned_game.Reset(::OpenProcess(
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | SYNCHRONIZE, FALSE, args.target_pid));
        h_game = owned_game.Get();
    }

    if (named_mode) {
        EmitWatcherJson(true, ::GetCurrentProcessId(), {});
    }

    if (h_game == nullptr) {
        ::UnmapViewOfFile(layout);
        return 1;
    }

    const std::filesystem::path dump_dir =
        args.dump_dir.empty() ? std::filesystem::temp_directory_path()
                              : std::filesystem::path(args.dump_dir);
    CrashMailbox& mb = layout->mailbox;

    for (;;) {
        HANDLE waits[2] = {h_req, h_game};
        const DWORD rc = ::WaitForMultipleObjects(2, waits, FALSE, INFINITE);
        if (rc != WAIT_OBJECT_0) {
            break;  // Target game process exited
        }

        uint32_t expected = static_cast<uint32_t>(CrashState::Pending);
        if (!mb.state.compare_exchange_strong(
                expected, static_cast<uint32_t>(CrashState::Dumping),
                std::memory_order_acq_rel, std::memory_order_acquire)) {
            continue;
        }

        const uint64_t cur_seq = mb.seq.load(std::memory_order_acquire);
        mb.dump_path_utf8[0] = '\0';

        // Bounded module_id string from shared memory
        const size_t mid_len = ::strnlen(mb.module_id, sizeof(mb.module_id) - 1);
        const std::string module_id(mb.module_id, mid_len);

        if (SanitizeDumpModuleId(module_id)) {
            if (auto write_dump_fn = LoadSystemMiniDumpWriteDump(); write_dump_fn != nullptr) {
                std::error_code ec;
                std::filesystem::create_directories(dump_dir, ec);
                if (!ec) {
                    const std::string fname =
                        "molo-fault-" + module_id + "-" + std::to_string(cur_seq) + ".dmp";
                    const auto out_path = dump_dir / Utf8ToWide(fname);
                    UniqueHandle hfile(::CreateFileW(
                        out_path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                        FILE_ATTRIBUTE_NORMAL, nullptr));
                    if (hfile) {
                        EXCEPTION_RECORD local_er{};
                        local_er.ExceptionCode = mb.er.ExceptionCode;
                        local_er.ExceptionFlags = mb.er.ExceptionFlags;
                        local_er.ExceptionRecord = nullptr;
                        local_er.ExceptionAddress =
                            reinterpret_cast<PVOID>(static_cast<uintptr_t>(mb.er.ExceptionAddress));
                        local_er.NumberParameters =
                            (std::min<DWORD>)(mb.er.NumberParameters, EXCEPTION_MAXIMUM_PARAMETERS);
                        for (DWORD i = 0; i < local_er.NumberParameters; ++i) {
                            local_er.ExceptionInformation[i] =
                                static_cast<ULONG_PTR>(mb.er.ExceptionInformation[i]);
                        }

                        CONTEXT local_ctx = mb.ctx;
                        EXCEPTION_POINTERS local_ep{};
                        local_ep.ExceptionRecord = &local_er;
                        local_ep.ContextRecord = &local_ctx;

                        MINIDUMP_EXCEPTION_INFORMATION mei{};
                        mei.ThreadId = mb.faulting_tid;
                        mei.ExceptionPointers = &local_ep;
                        mei.ClientPointers = FALSE;  // Safe local copy (never MiniDumpWithHandleData)

                        if (write_dump_fn(
                                h_game, args.target_pid, hfile.Get(), MiniDumpNormal, &mei,
                                nullptr, nullptr)) {
                            const std::string path_utf8 = WideToUtf8(out_path.wstring());
                            const size_t copy_n =
                                (std::min)(path_utf8.size(), sizeof(mb.dump_path_utf8) - 1);
                            std::memcpy(mb.dump_path_utf8, path_utf8.data(), copy_n);
                            mb.dump_path_utf8[copy_n] = '\0';
                        }
                    }
                    RotateModuleDumps(dump_dir, module_id, 2, 8);
                }
            }
        }

        // Unconditionally release mailbox & wake waiting faulting thread even on MiniDump error!
        mb.done_seq.store(cur_seq, std::memory_order_release);
        mb.state.store(static_cast<uint32_t>(CrashState::Idle), std::memory_order_release);
        ::SetEvent(h_done);
    }

    ::UnmapViewOfFile(layout);
    return 0;
}

}  // namespace molo
