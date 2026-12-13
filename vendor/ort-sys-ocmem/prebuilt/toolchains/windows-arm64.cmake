# Toolchain for building ONNX Runtime for Windows ARM64 with Ninja.
#
# Run the build from a `vcvarsall.bat x64_arm64` environment. CMAKE_SYSTEM_PROCESSOR
# must be explicit: ONNX Runtime's detect_onnxruntime_target_platform.cmake reads
# it for non-Visual-Studio generators, and without it MLAS assumes x64 and
# compiles AVX/AVX2 kernels that cannot link on ARM64.
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR ARM64)

set(CMAKE_C_COMPILER cl)
set(CMAKE_CXX_COMPILER cl)
set(CMAKE_RC_COMPILER rc)

# Ninja does not infer the linker machine from cl, so state it explicitly.
set(CMAKE_EXE_LINKER_FLAGS_INIT "/machine:ARM64")
set(CMAKE_SHARED_LINKER_FLAGS_INIT "/machine:ARM64")
