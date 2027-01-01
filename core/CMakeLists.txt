cmake_minimum_required(VERSION 3.24)
project(MoLoCore LANGUAGES CXX)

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

FetchContent_MakeAvailable(nlohmann_json Catch2)

add_library(molo_core_lib STATIC
    src/memory/pattern_scanner.cpp
    src/memory/pe_inspector.cpp
    src/ipc/ipc_framing.cpp
    src/ipc/ipc_router.cpp
    src/ipc/pipe_client.cpp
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
