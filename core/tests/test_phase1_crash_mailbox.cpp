#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <thread>
#include <vector>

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

TEST_CASE("CrashMailbox layout, module_id sanitization, and per-module/global dump rotation",
          "[c4_dump_rotation_and_sanitize]") {
    STATIC_REQUIRE(sizeof(molo::SharedMemoryLayout) <= molo::kSharedMemBytes);
    STATIC_REQUIRE(offsetof(molo::SharedMemoryLayout, mailbox) == sizeof(molo::Phase1State));
    STATIC_REQUIRE(alignof(decltype(molo::CrashMailbox::seq)) == 8);
    STATIC_REQUIRE(alignof(decltype(molo::CrashMailbox::done_seq)) == 8);
    STATIC_REQUIRE(std::atomic<uint64_t>::is_always_lock_free);

    REQUIRE_FALSE(molo::SanitizeDumpModuleId("../../evil"));
    REQUIRE_FALSE(molo::SanitizeDumpModuleId(""));
    REQUIRE_FALSE(molo::SanitizeDumpModuleId(std::string(33, 'a')));
    REQUIRE_FALSE(molo::SanitizeDumpModuleId("mod:ads"));
    REQUIRE(molo::SanitizeDumpModuleId("hello_mod-1"));
    REQUIRE(molo::SanitizeDumpModuleId(std::string(32, 'z')));

    const auto tmp = std::filesystem::temp_directory_path() / "molo_test_dump_rotation_c4";
    std::error_code ec;
    std::filesystem::remove_all(tmp, ec);
    std::filesystem::create_directories(tmp, ec);

    // Create 5 dumps for mod_a and 2 for mod_b -> mod_a trimmed to <= 2, both mod_b preserved
    for (int i = 1; i <= 5; ++i) {
        std::ofstream f(tmp / ("molo-fault-mod_a-" + std::to_string(i) + ".dmp"),
                        std::ios::binary);
        f << "dump" << i;
        ::Sleep(15);
    }
    for (int i = 1; i <= 2; ++i) {
        std::ofstream f(tmp / ("molo-fault-mod_b-" + std::to_string(i) + ".dmp"),
                        std::ios::binary);
        f << "b" << i;
        ::Sleep(15);
    }
    molo::RotateModuleDumps(tmp, "mod_a", 2, 8);
    size_t count_a = 0;
    size_t count_b = 0;
    for (const auto& entry : std::filesystem::directory_iterator(tmp)) {
        const auto name = entry.path().filename().string();
        if (name.starts_with("molo-fault-mod_a-")) ++count_a;
        if (name.starts_with("molo-fault-mod_b-")) ++count_b;
    }
    REQUIRE(count_a <= 2);
    REQUIRE(count_b == 2);

    // Add 10 distinct modules -> total capped at <= 8
    for (int i = 1; i <= 10; ++i) {
        const std::string mid = "mod_other_" + std::to_string(i);
        std::ofstream f(tmp / ("molo-fault-" + mid + "-1.dmp"), std::ios::binary);
        f << "o" << i;
        ::Sleep(15);
        molo::RotateModuleDumps(tmp, mid, 2, 8);
    }
    size_t total = 0;
    for (const auto& entry : std::filesystem::directory_iterator(tmp)) {
        if (entry.path().extension() == ".dmp") ++total;
    }
    REQUIRE(total <= 8);
    std::filesystem::remove_all(tmp, ec);
}

TEST_CASE("Dead dump-watcher breaks CrashMailbox wait immediately without waiting 3s",
          "[c3_dead_watcher_immediate_break]") {
    molo::CrashMailbox mb{};
    mb.state.store(static_cast<uint32_t>(molo::CrashState::Pending), std::memory_order_release);
    mb.seq.store(1, std::memory_order_release);
    mb.done_seq.store(0, std::memory_order_release);

    HANDLE h_req = ::CreateEventW(nullptr, FALSE, FALSE, nullptr);
    HANDLE h_done = ::CreateEventW(nullptr, FALSE, FALSE, nullptr);
    // Use an already-signaled manual event as a stand-in for a terminated watcher process handle!
    HANDLE h_dead_watcher = ::CreateEventW(nullptr, TRUE, TRUE, nullptr);

    molo::CrashMailboxBinding binding{&mb, h_req, h_done, h_dead_watcher};
    const auto t0 = std::chrono::steady_clock::now();
    const bool completed = molo::WaitForCrashDumpCompletion(&binding, 1, 3000);
    const auto elapsed_ms =
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t0)
            .count();

    REQUIRE_FALSE(completed);
    REQUIRE(elapsed_ms < 200);
    // C-2 regression: failed wait must unwind Pending/Dumping back to Idle so future crashes aren't wedged
    REQUIRE(mb.state.load(std::memory_order_acquire) ==
            static_cast<uint32_t>(molo::CrashState::Idle));
    REQUIRE(molo::TryClaimCrashMailbox(&mb));

    ::CloseHandle(h_req);
    ::CloseHandle(h_done);
    ::CloseHandle(h_dead_watcher);
}

TEST_CASE("8-thread concurrent fault storm and stack overflow CAS accounting",
          "[c2_stack_overflow_and_storm]") {
    molo::CrashMailbox mb{};
    mb.state.store(static_cast<uint32_t>(molo::CrashState::Idle), std::memory_order_release);
    mb.seq.store(0, std::memory_order_release);
    mb.done_seq.store(0, std::memory_order_release);
    mb.dropped_crash_dumps.store(0, std::memory_order_release);

    // 8 threads race to claim CrashMailbox::Idle -> Writing simultaneously: exactly 1 wins, 7 drop!
    std::atomic<int> winners{0};
    std::atomic<bool> go{false};
    std::vector<std::thread> threads;
    for (int i = 0; i < 8; ++i) {
        threads.emplace_back([&]() {
            while (!go.load(std::memory_order_acquire)) {
                std::this_thread::yield();
            }
            if (molo::TryClaimCrashMailbox(&mb)) {
                winners.fetch_add(1, std::memory_order_relaxed);
            }
        });
    }
    go.store(true, std::memory_order_release);
    for (auto& t : threads) {
        t.join();
    }
    REQUIRE(winners.load() == 1);
    REQUIRE(mb.dropped_crash_dumps.load() == 7);
}
