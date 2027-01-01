cmake_minimum_required(VERSION 3.24)
project(hello_molo_plugin LANGUAGES CXX)

if(NOT WIN32 OR NOT CMAKE_SIZEOF_VOID_P EQUAL 4)
    message(FATAL_ERROR "MoLo native-x86 plugins MUST be built for 32-bit Windows (-A Win32).")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

set(MOLO_SDK_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../core/include" CACHE PATH "Path to MoLo SDK headers")

add_library(hello_molo_plugin SHARED plugin.cpp)
target_include_directories(hello_molo_plugin PRIVATE "${MOLO_SDK_INCLUDE_DIR}")

if(MSVC)
    target_compile_options(hello_molo_plugin PRIVATE /W4 /permissive- /Zc:__cplusplus /EHsc /utf-8)
endif()
