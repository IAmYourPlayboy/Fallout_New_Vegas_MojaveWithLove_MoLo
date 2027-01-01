cmake_minimum_required(VERSION 3.24)
project(MoLoCore LANGUAGES C CXX)

if(NOT WIN32)
    message(FATAL_ERROR "MoLo.Core requires Windows.")
endif()

if(NOT CMAKE_SIZEOF_VOID_P EQUAL 4)
    message(FATAL_ERROR "MoLo.Core MUST be built as 32-bit x86 (Win32). Reconfigure with -A Win32.")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

include(FetchContent)

FetchContent_Declare(
    nlohmann_json
    URL https://github.com/nlohmann/json/releases/download/v3.11.3/json.tar.xz
    URL_HASH SHA256=d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

FetchContent_Declare(
    Catch2
    URL https://github.com/catchorg/Catch2/archive/refs/tags/v3.7.1.tar.gz
    URL_HASH SHA256=c991b247a1a0d7bb9c39aa35faf0fe9e19764213f28ffba3109388e62ee0269c
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

set(CMAKE_DISABLE_FIND_PACKAGE_Doxygen ON CACHE BOOL "" FORCE)
set(ZYCORE_BUILD_SHARED_LIB OFF CACHE BOOL "" FORCE)
set(ZYCORE_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(ZYCORE_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(ZYCORE_BUILD_DOXYGEN OFF CACHE BOOL "" FORCE)
FetchContent_Declare(
    Zycore
    URL https://github.com/zyantific/zycore-c/archive/refs/tags/v1.5.1.tar.gz
    URL_HASH SHA256=292ec0b30a68a6be416119756238efb5ab34122de80cca884e269e28f6fc126b
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

FetchContent_MakeAvailable(nlohmann_json Catch2 Zycore)

# Expose FetchContent Zycore to Zydis's find_package(Zycore QUIET) without git submodule fetch
file(MAKE_DIRECTORY "${CMAKE_BINARY_DIR}/_zycore_find")
file(WRITE "${CMAKE_BINARY_DIR}/_zycore_find/ZycoreConfig.cmake" "set(Zycore_FOUND TRUE)\n")
list(APPEND CMAKE_PREFIX_PATH "${CMAKE_BINARY_DIR}/_zycore_find")

set(ZYDIS_BUILD_SHARED_LIB OFF CACHE BOOL "" FORCE)
set(ZYDIS_BUILD_TOOLS OFF CACHE BOOL "" FORCE)
set(ZYDIS_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(ZYDIS_BUILD_MAN OFF CACHE BOOL "" FORCE)
set(ZYDIS_BUILD_DOXYGEN OFF CACHE BOOL "" FORCE)
set(ZYDIS_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_DECODER ON CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_ENCODER OFF CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_FORMATTER OFF CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_AVX512 OFF CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_KNC OFF CACHE BOOL "" FORCE)
set(ZYDIS_FEATURE_SEGMENT OFF CACHE BOOL "" FORCE)
FetchContent_Declare(
    Zydis
    URL https://github.com/zyantific/zydis/archive/refs/tags/v4.1.0.tar.gz
    URL_HASH SHA256=31f23de8abb4cc2efa0fd0e827bbabcaa0f3d00fcaed8598e05295ba7b3806ad
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

set(SAFETYHOOK_BUILD_DOCS OFF CACHE BOOL "" FORCE)
set(SAFETYHOOK_BUILD_TEST OFF CACHE BOOL "" FORCE)
set(SAFETYHOOK_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(SAFETYHOOK_AMALGAMATE OFF CACHE BOOL "" FORCE)
set(SAFETYHOOK_FETCH_ZYDIS ON CACHE BOOL "" FORCE)
FetchContent_Declare(
    safetyhook
    URL https://github.com/cursey/safetyhook/archive/refs/tags/v0.6.9.tar.gz
    URL_HASH SHA256=2cd773fbcec62945e8fae4b1858ecc77e7cfa84d55df694cb38676d440dd47d2
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

FetchContent_MakeAvailable(Zydis safetyhook)

# SafetyHook v0.6.9 os.windows.cpp guards kernel32!VirtualProtect against PAGE_READWRITE NX self-fault
# during trap_threads(), but misses ntdll.dll (where NtProtectVirtualMemory shares the 4 KiB WOW64
# syscall-stub page with NtCreateFile/NtClose). Keep ntdll.dll executable during the 5-byte E9 write
# before trap_threads() immediately restores from_protect (PAGE_EXECUTE_READ).
set(_molo_sh_os_win "${safetyhook_SOURCE_DIR}/src/os.windows.cpp")
file(READ "${_molo_sh_os_win}" _molo_sh_os_src)
if(NOT _molo_sh_os_src MATCHES "GetModuleHandleW\\(L\"ntdll\\.dll\"\\)")
    set(_molo_sh_orig "if (from_mbi.AllocationBase == find_me_mbi.AllocationBase || to_mbi.AllocationBase == find_me_mbi.AllocationBase)")
    set(_molo_sh_repl "const void* ntdll_base = reinterpret_cast<const void*>(GetModuleHandleW(L\"ntdll.dll\"));\n    if (from_mbi.AllocationBase == find_me_mbi.AllocationBase || to_mbi.AllocationBase == find_me_mbi.AllocationBase || from_mbi.AllocationBase == ntdll_base || to_mbi.AllocationBase == ntdll_base)")
    string(FIND "${_molo_sh_os_src}" "${_molo_sh_orig}" _molo_sh_pos)
    if(_molo_sh_pos EQUAL -1)
        message(FATAL_ERROR "Failed to locate trap_threads() protection check in SafetyHook os.windows.cpp")
    endif()
    string(REPLACE "${_molo_sh_orig}" "${_molo_sh_repl}" _molo_sh_os_patched "${_molo_sh_os_src}")
    file(WRITE "${_molo_sh_os_win}" "${_molo_sh_os_patched}")
endif()

add_library(molo_core_lib STATIC
    src/memory/pattern_scanner.cpp
    src/memory/pe_inspector.cpp
    src/ipc/ipc_framing.cpp
    src/ipc/ipc_router.cpp
    src/ipc/pipe_client.cpp
    src/vfs/vfs_manifest.cpp
    src/vfs/vfs_path.cpp
    src/vfs/vfs_hooks.cpp
    src/sdk/hook_slab.cpp
    src/sdk/cabi_plugin_adapter.cpp
    src/xnvse_bridge.cpp
    src/core_config.cpp
    src/session_handshake.cpp
    src/module_host.cpp
    src/modules/heartbeat_module.cpp
    src/core_runtime.cpp
)

target_include_directories(molo_core_lib PUBLIC
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)

target_link_libraries(molo_core_lib PUBLIC
    nlohmann_json::nlohmann_json
    safetyhook::safetyhook
    bcrypt
)

if(MSVC)
    target_compile_options(molo_core_lib PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_library(MoLo.Core SHARED
    src/dllmain.cpp
)

set_target_properties(MoLo.Core PROPERTIES
    OUTPUT_NAME "MoLo.Core"
)

target_link_libraries(MoLo.Core PRIVATE
    molo_core_lib
)

if(MSVC)
    target_compile_options(MoLo.Core PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_library(molo_xnvse_shim SHARED
    src/xnvse_shim/shim_main.cpp
)

set_target_properties(molo_xnvse_shim PROPERTIES
    OUTPUT_NAME "molo_xnvse_shim"
    MSVC_RUNTIME_LIBRARY "MultiThreaded"
)

target_include_directories(molo_xnvse_shim PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)

if(MSVC)
    target_compile_options(molo_xnvse_shim PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_executable(molo-bootstrap-x86
    src/bootstrap/main.cpp
    src/bootstrap/dump_watcher.cpp
)

target_link_libraries(molo-bootstrap-x86 PRIVATE
    molo_core_lib
    shell32
    advapi32
)

if(MSVC)
    target_compile_options(molo-bootstrap-x86 PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

enable_testing()

add_executable(molo_core_tests
    tests/test_pattern_scanner.cpp
    tests/test_pe_inspector.cpp
    tests/test_ipc_framing.cpp
    tests/test_ipc_router.cpp
    tests/test_session_handshake.cpp
    tests/test_module_host.cpp
    tests/test_core_config.cpp
    tests/test_phase1_crash_mailbox.cpp
)

target_link_libraries(molo_core_tests PRIVATE
    molo_core_lib
    Catch2::Catch2WithMain
)

if(MSVC)
    target_compile_options(molo_core_tests PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_executable(molo_vfs_tests
    tests/test_vfs_path.cpp
    tests/test_vfs_hooks.cpp
)

target_link_libraries(molo_vfs_tests PRIVATE
    molo_core_lib
    Catch2::Catch2WithMain
)

if(MSVC)
    target_compile_options(molo_vfs_tests PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_library(molo_test_dummy_plugin SHARED
    tests/test_dummy_plugin.cpp
)
target_include_directories(molo_test_dummy_plugin PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(MSVC)
    target_compile_options(molo_test_dummy_plugin PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_library(hello_molo_plugin SHARED
    ../examples/hello_molo_plugin/plugin.cpp
)
target_include_directories(hello_molo_plugin PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(MSVC)
    target_compile_options(hello_molo_plugin PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()

add_executable(molo_sdk_tests
    tests/test_c11_abi.c
    tests/test_cabi_sdk.cpp
    tests/test_hook_slab.cpp
    tests/test_xnvse_shim.cpp
)
add_dependencies(molo_sdk_tests molo_test_dummy_plugin molo_xnvse_shim hello_molo_plugin molo-bootstrap-x86)

target_link_libraries(molo_sdk_tests PRIVATE
    molo_core_lib
    Catch2::Catch2WithMain
)

if(MSVC)
    set_source_files_properties(tests/test_c11_abi.c PROPERTIES
        LANGUAGE C
        COMPILE_OPTIONS "/TC;/std:c11;/W4;/WX;/utf-8"
    )
    set_source_files_properties(
        tests/test_cabi_sdk.cpp
        tests/test_hook_slab.cpp
        tests/test_xnvse_shim.cpp
        PROPERTIES
        COMPILE_OPTIONS "/W4;/permissive-;/Zc:__cplusplus;/EHsc;/utf-8"
    )
endif()

include(CTest)
add_test(NAME molo_core_tests COMMAND molo_core_tests)
add_test(NAME test_phase1_crash_mailbox COMMAND molo_core_tests "[test_phase1_crash_mailbox]")
add_test(NAME a4_handle_whitelist_audit COMMAND molo_core_tests "[a4_handle_whitelist_audit]")
add_test(NAME c2_stack_overflow_and_storm COMMAND molo_core_tests "[c2_stack_overflow_and_storm]")
add_test(NAME c3_dead_watcher_immediate_break COMMAND molo_core_tests "[c3_dead_watcher_immediate_break]")
add_test(NAME c4_dump_rotation_and_sanitize COMMAND molo_core_tests "[c4_dump_rotation_and_sanitize]")
add_test(NAME test_ipc_framing COMMAND molo_core_tests "[test_ipc_framing]")
add_test(NAME test_ipc_router COMMAND molo_core_tests "[test_ipc_router]")
add_test(NAME a5_detach_shutdown_stress COMMAND molo_core_tests "[a5_detach_shutdown_stress]")
add_test(NAME molo_vfs_tests COMMAND molo_vfs_tests)
add_test(NAME b8_path_edges COMMAND molo_vfs_tests "[b8_path_edges]")
add_test(NAME b1_creating_dispositions COMMAND molo_vfs_tests "[b1_creating_dispositions]")
add_test(NAME b2_maximum_allowed_no_cow COMMAND molo_vfs_tests "[b2_maximum_allowed_no_cow]")
add_test(NAME b3_dispositions_and_posix_whiteout COMMAND molo_vfs_tests "[b3_dispositions_and_posix_whiteout]")
add_test(NAME b7_query_directory_all_8_classes COMMAND molo_vfs_tests "[b7_query_directory_all_8_classes]")
add_test(NAME b4_two_handle_anti_zombie COMMAND molo_vfs_tests "[b4_two_handle_anti_zombie]")
add_test(NAME b9_multithread_100k_stress COMMAND molo_vfs_tests "[b9_multithread_100k_stress]")
add_test(NAME b5_rename_2x2_matrix COMMAND molo_vfs_tests "[b5_rename_2x2_matrix]")
add_test(NAME b6_cross_volume_and_case4_detach COMMAND molo_vfs_tests "[b6_cross_volume_and_case4_detach]")
add_test(NAME molo_sdk_tests COMMAND molo_sdk_tests)
add_test(NAME test_c11_abi COMMAND molo_sdk_tests "[test_c11_abi]")
add_test(NAME test_cabi_sdk COMMAND molo_sdk_tests "[test_cabi_sdk]")
add_test(NAME d2_mid_hook_regs_eflags_lasterr COMMAND molo_sdk_tests "[d2_mid_hook_regs_eflags_lasterr]")
add_test(NAME d3_tls_deadlock_and_dekker COMMAND molo_sdk_tests "[d3_tls_deadlock_and_dekker]")
add_test(NAME d4_wx_slab_quota_chaining COMMAND molo_sdk_tests "[d4_wx_slab_quota_chaining]")
add_test(NAME d5_anti_toctou COMMAND molo_sdk_tests "[d5_anti_toctou]")
add_test(NAME d6_tick_budget_watchdog COMMAND molo_sdk_tests "[d6_tick_budget_watchdog]")
add_test(NAME test_xnvse_shim COMMAND molo_sdk_tests "[test_xnvse_shim]")
add_test(NAME c1_out_of_proc_av_quarantine COMMAND molo_sdk_tests "[c1_out_of_proc_av_quarantine]")
