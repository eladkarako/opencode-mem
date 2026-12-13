# Builds ONNX Runtime as a single bundled static library.
#
# Adapted from Antinode-Audio/onnxruntime-build `static_lib`
# (https://github.com/Antinode-Audio/onnxruntime-build, MIT), which is the same
# wrapper used to produce the upstream static archives that used to be bundled
# with this repository. Kept here so the archives can be rebuilt from source.
#
# Usage:
#   cmake -G Ninja -S vendor/ort-sys-ocmem/prebuilt/static-lib \
#         -B <build-dir> \
#         -DONNXRUNTIME_SOURCE_DIR=<onnxruntime source tree> \
#         -DCMAKE_BUILD_TYPE=Release
#   cmake --build <build-dir> --parallel
#
# The result is `onnxruntime_static_lib.lib` (MSVC) or
# `libonnxruntime_static_lib.a` (GNU/Android). It contains ONNX Runtime and all
# of its static dependencies, so the Rust side only has to link one file.

cmake_minimum_required(VERSION 3.28)
project(onnxruntime_static_lib LANGUAGES C CXX)

if(NOT DEFINED ONNXRUNTIME_SOURCE_DIR)
    message(FATAL_ERROR "Pass -DONNXRUNTIME_SOURCE_DIR=/path/to/onnxruntime")
endif()

# Static MSVC runtime. The archives are consumed by a Rust binary built with
# `+crt-static`; mixing /MT and /MD fails with LNK2005 at the final link.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
set(ONNX_USE_MSVC_STATIC_RUNTIME ON CACHE BOOL "" FORCE)
set(protobuf_MSVC_STATIC_RUNTIME ON CACHE BOOL "" FORCE)
set(ABSL_MSVC_STATIC_RUNTIME ON CACHE BOOL "" FORCE)

set(onnxruntime_BUILD_SHARED_LIB OFF CACHE BOOL "" FORCE)

# ONNX Runtime compiles with warnings-as-errors. 32-bit MSVC trips
# C4702 (unreachable code) inside abseil's container_memory.h and C4319
# (zero extending '~' result) inside nchwc_transformer.cc, so silence those two
# warnings for every target instead of patching third-party/carried code.
if(MSVC)
    add_compile_options(/wd4702 /wd4319)
endif()

# Suppress C++23 deprecation warnings from the toolchain's standard library.
add_compile_definitions(_SILENCE_ALL_CXX23_DEPRECATION_WARNINGS)

# Static archives must be position independent so they can be linked into
# pie executables (the Rust default on Linux).
if(UNIX AND NOT APPLE)
    set(CMAKE_POSITION_INDEPENDENT_CODE ON)
    add_compile_options(-fPIC)
endif()

add_subdirectory(${ONNXRUNTIME_SOURCE_DIR}/cmake onnxruntime EXCLUDE_FROM_ALL)

# The component libraries that make up the ONNX Runtime API, in the order the
# upstream wrapper collects them. Transitive static dependencies (protobuf,
# abseil, re2, onnx, cpuinfo, ...) are appended by recursively walking
# LINK_LIBRARIES in bundle_static_library.cmake.
set(BUNDLE_LIBS
    onnxruntime_session
    onnxruntime_optimizer
    onnxruntime_providers
    onnxruntime_util
    onnxruntime_framework
    onnxruntime_graph
    onnxruntime_mlas
    onnxruntime_common
    onnxruntime_flatbuffers
    onnx_test_data_proto
    onnx
    onnx_proto
    libprotobuf-lite
    re2
    absl_base
    absl_throw_delegate
    absl_raw_hash_set
    absl_hash
    absl_city
    absl_low_level_hash
    cpuinfo
)

include(bundle_static_library.cmake)
bundle_static_library(onnxruntime_static_lib ${BUNDLE_LIBS})
