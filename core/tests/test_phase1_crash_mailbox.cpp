#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <cstddef>
#include <cstdint>
#include <string>

#include "molo/phase1_shared.hpp"
#include "molo/session_handshake.hpp"

TEST_CASE("Phase1State layout and expected_pid overrides stale MOLO_SESSION_ID",
          "[test_phase1_crash_mailbox][a3_steam_attach_watcher_verify]") {
    STATIC_REQUIRE(sizeof(molo::Phase1State) == 128);
    STATIC_REQUIRE(offsetof(molo::Phase1State, expected_pid) !=
                   offsetof(molo::Phase1State, watcher_pid));
    STATIC_REQUIRE(offsetof(molo::Phase1State, watcher_pid) !=
                   offsetof(molo::Phase1State, watcher_process_handle));

    molo::SessionHandshake hs{};
    hs.session_id = "new-sid";
    hs.pipe_name = R"(\\.\pipe\MoLo_IPC_new-sid)";
    hs.edition = "SteamPCR";
    hs.expected_exe_path = R"(D:\FNV\FalloutNV.exe)";
    hs.expires_at_unix_ms = 999999999999ULL;
    hs.crash_shm_name = R"(Local\molo-shm-new)";

    molo::Phase1State shm{};
    shm.struct_size = sizeof(shm);
    shm.expected_pid = 5150;

    // Stale inherited MOLO_SESSION_ID="old-sid" MUST be overridden when Phase1State.expected_pid == current_pid
    REQUIRE(molo::ValidateSessionForCurrentProcess(
        hs, &shm, "old-sid", 5150, R"(D:\FNV\FalloutNV.exe)", 1000));
    REQUIRE_FALSE(molo::ValidateSessionForCurrentProcess(
        hs, &shm, "old-sid", 9999, R"(D:\FNV\FalloutNV.exe)", 1000));

    // Spoofed watcher_pid pointing to current test executable (NOT molo-bootstrap-x86.exe) must be rejected!
    HANDLE spoofed_handle = nullptr;
    REQUIRE_FALSE(molo::IsExpectedWatcherProcess(::GetCurrentProcessId(), &spoofed_handle));
    REQUIRE(spoofed_handle == nullptr);
}

TEST_CASE("ClearInheritFlagOnHandles strips HANDLE_FLAG_INHERIT on all 4 init handles",
          "[a4_handle_whitelist_audit]") {
    SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.bInheritHandle = TRUE;

    molo::InheritedInitHandles h{};
    h.phase1_done = ::CreateEventW(&sa, TRUE, FALSE, nullptr);
    h.shared_mem =
        ::CreateFileMappingW(INVALID_HANDLE_VALUE, &sa, PAGE_READWRITE, 0, 2048, nullptr);
    h.crash_req = ::CreateEventW(&sa, FALSE, FALSE, nullptr);
    h.crash_done = ::CreateEventW(&sa, FALSE, FALSE, nullptr);

    REQUIRE(h.phase1_done != nullptr);
    REQUIRE(h.shared_mem != nullptr);
    REQUIRE(h.crash_req != nullptr);
    REQUIRE(h.crash_done != nullptr);

    molo::ClearInheritFlagOnHandles(h);

    HANDLE all[4] = {h.phase1_done, h.shared_mem, h.crash_req, h.crash_done};
    for (HANDLE cur : all) {
        DWORD flags = 0;
        REQUIRE(::GetHandleInformation(cur, &flags) != FALSE);
        REQUIRE((flags & HANDLE_FLAG_INHERIT) == 0);
        ::CloseHandle(cur);
    }
}
