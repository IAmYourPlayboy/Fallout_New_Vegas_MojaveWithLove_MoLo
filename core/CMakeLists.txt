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
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

FetchContent_Declare(
    Catch2
    URL https://github.com/catchorg/Catch2/archive/refs/tags/v3.7.1.tar.gz
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
)

FetchContent_MakeAvailable(nlohmann_json Catch2)

add_library(molo_core_lib STATIC
    src/memory/pattern_scanner.cpp
    src/memory/pe_inspector.cpp
    src/ipc/ipc_framing.cpp
)

target_include_directories(molo_core_lib PUBLIC
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)

target_link_libraries(molo_core_lib PUBLIC
    nlohmann_json::nlohmann_json
)

if(MSVC)
    target_compile_options(molo_core_lib PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc)
endif()

enable_testing()

add_executable(molo_core_tests
    tests/test_pattern_scanner.cpp
    tests/test_pe_inspector.cpp
    tests/test_ipc_framing.cpp
)

target_link_libraries(molo_core_tests PRIVATE
    molo_core_lib
    Catch2::Catch2WithMain
)

if(MSVC)
    target_compile_options(molo_core_tests PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc)
endif()

include(CTest)
add_test(NAME molo_core_tests COMMAND molo_core_tests)
