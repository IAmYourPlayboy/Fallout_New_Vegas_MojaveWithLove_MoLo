#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <cstdint>
#include <string>

namespace molo {

struct DumpWatcherArgs {
    DWORD target_pid = 0;
    HANDLE shm_handle = nullptr;
    HANDLE req_event = nullptr;
    HANDLE done_event = nullptr;
    HANDLE game_handle = nullptr;
    std::wstring shm_name;
    std::wstring req_name;
    std::wstring done_name;
    std::wstring dump_dir;
};

int RunDumpWatcherMode(const DumpWatcherArgs& args);

}  // namespace molo
