# Toolchain for building ONNX Runtime for Windows x64 with Ninja.
#
# Run the build from a `vcvarsall.bat x64` environment. CMAKE_SYSTEM_PROCESSOR
# must be explicit: ONNX Runtime's detect_onnxruntime_target_platform.cmake reads
# it for non-Visual-Studio generators, and the wrong value makes MLAS compile
# kernels for a different architecture.
#
# The value has to satisfy two consumers: ONNX Runtime accepts x64/x86_64/AMD64,
# and cpuinfo (a dependency) accepts AMD64/x86_64 but not "x64". With "x64" it
# warns "not supported in cpuinfo", builds its stub, and the link then fails on
# cpuinfo_x86_windows_init. "x86_64" is understood by both.
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR x86_64)

set(CMAKE_C_COMPILER cl)
set(CMAKE_CXX_COMPILER cl)
set(CMAKE_RC_COMPILER rc)

# Ninja does not infer the linker machine from cl, so state it explicitly.
set(CMAKE_EXE_LINKER_FLAGS_INIT "/machine:x64")
set(CMAKE_SHARED_LINKER_FLAGS_INIT "/machine:x64")
