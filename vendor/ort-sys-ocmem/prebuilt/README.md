# ONNX Runtime source-build assets

Everything needed to rebuild the static ONNX Runtime archives that are linked
into the `opencode-mem` binary. `../README-opencode-mem.md` documents the
resulting archives; `__03_build_onnxruntime_archives.cmd` in the repository root
drives this directory.

```text
build-linux.sh                  builds one Linux/Android archive inside WSL
patches/onnx-scoped-resource.h  known-good ONNX header restored after patching
static-lib/CMakeLists.txt       bundles ONNX Runtime into one static library
static-lib/bundle_static_library.cmake
                                recursive static-library bundler (Antinode, MIT)
toolchains/windows-*.cmake      Ninja toolchains for the MSVC builds
tools/patch.cmd                 GNU patch wrapper for Windows
tools/patch.sh                  GNU patch wrapper for Linux/WSL
```

## Why a wrapper

ONNX Runtime's own build produces ten or so component libraries plus its
dependencies (protobuf, abseil, re2, onnx, cpuinfo, flatbuffers, ...). The
Rust side links a single file per target, so `static-lib` builds ONNX Runtime
with `EXCLUDE_FROM_ALL`, then merges every component library into
`onnxruntime_static_lib.lib` (MSVC) or `libonnxruntime_static_lib.a`
(GNU/Android) using the Antinode bundler.

The wrapper is adapted from
[Antinode-Audio/onnxruntime-build](https://github.com/Antinode-Audio/onnxruntime-build)
(MIT). It is vendored so the archives can be reproduced without network access
to that repository, and every archive bundled here is built from source with it.

## How it runs

`__03_build_onnxruntime_archives.cmd` prepares the sources once and then, per
target:

- **Windows MSVC** (`x86_64`, `i686`, `aarch64`): configures with Ninja from
  `vcvarsall.bat` and the matching `toolchains/windows-*.cmake`, builds
  `onnxruntime_static_lib.lib`, compresses it to `onnxruntime.lib.7z`. Visual
  Studio is located through `vswhere` with `-all`, because Visual Studio 2026
  reports `isComplete=false` and is invisible to the default query; if that
  finds nothing the script scans `Program Files` for `vcvarsall.bat`.
  Device discovery is disabled (`-Donnxruntime_DISABLE_DEVICE_DISCOVERY=ON`)
  because the Rust side only uses the CPU provider; that keeps the GPU/NPU
  probe libraries (`dxgi`, `d3d12`, `setupapi`) out of the executable.
- **Linux and Android**: forwards the build to WSL and
  `build-linux.sh <triple>`, which generates a CMake toolchain file for the
  triple (or uses the NDK's `android.toolchain.cmake`), builds
  `libonnxruntime_static_lib.a`, strips debug info, copies it to
  `../onnxruntime/<triple>/libonnxruntime.a`, and reports its size and SHA-256.
  The orchestrator then packs it into `libonnxruntime.a.7z` and deletes the raw
  file.

Each target uses its own build directory and is configured from scratch, so
changing a flag always takes effect. `OCMEM_KEEP_BUILD=1` keeps the build trees
for debugging (but note that a kept tree also keeps the old CMake cache and
flags). Rust dependencies are linked afterwards by `ort-sys`
(`build/static_link/mod.rs`): a static `libstdc++` for glibc, the musl
toolchain's static C++ runtime for musl, and `libc++_static` + `libc++abi` +
`libunwind` for Android, so no C++ shared library is required at run time.
Static `libstdc++` matters on glibc: ONNX Runtime prints log timestamps through
`std::chrono`'s `operator<<`, and GCC 15's libstdc++ implements it with
`std::format`, which would otherwise require `GLIBCXX_3.4.36` on the target.

## Build recipe

The recipe is ONNX Runtime 1.31.1 plus:

- MSVC `Release` with `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded` (`/MT`) and
  `ONNX_USE_MSVC_STATIC_RUNTIME` / `protobuf_MSVC_STATIC_RUNTIME` /
  `ABSL_MSVC_STATIC_RUNTIME`, to match Rust's `+crt-static`.
- `-fPIC` for Linux, so the archive links into PIE executables.
- `-msse2` for 32-bit x86 Linux. Rust's `i686-unknown-linux-*` targets and
  ONNX Runtime's own x86 kernels both assume SSE2; MLAS uses SSE intrinsics in
  files compiled without per-file flags.
- `-mfloat-abi=softfp` for the soft-float `armv7-unknown-linux-*-eabi` targets.
  ONNX Runtime always enables NEON for 32-bit ARM, and NEON intrinsics are
  rejected under the pure soft-float ABI. `softfp` keeps the soft-float calling
  convention (so it links with Rust's soft-float code) while allowing NEON
  instructions, which is what ONNX Runtime requires on ARMv7.
- `-include cstdint` (C++ only) for the musl targets. The libstdc++ shipped with
  the musl clang-cross toolchains does not pull `<cstdint>` in transitively, and
  `onnxruntime/core/framework/tensor_shape.h` uses `int64_t` without including
  it. The glibc toolchains and the NDK's libc++ both happen to provide it.
- `ONNX_CUSTOM_PROTOC_EXECUTABLE` pointing at a host x86-64 `protoc`, so no
  cross-compiled `protoc` has to run.
- `FLATBUFFERS_BUILD_FLATC=OFF` for the same reason.
- `FETCHCONTENT_SOURCE_DIR_ONNX` pointing at an ONNX release tarball. The ONNX
  Runtime source archive does not contain the `cmake/external/onnx` submodule.
- `/wd4702` and `/wd4319` on MSVC. 32-bit MSVC warns about unreachable code in
  abseil and about `~` zero-extension in `nchwc_transformer.cc`, and ONNX
  Runtime promotes warnings to errors.
- `CMAKE_SYSTEM_PROCESSOR` set explicitly in the Windows toolchain files. ONNX
  Runtime's platform detection otherwise assumes x64 for Ninja builds and
  compiles AVX kernels that cannot link on the requested architecture. The value
  must also be one cpuinfo understands: `x86_64` instead of `x64`, otherwise
  cpuinfo builds its "unsupported platform" stub and the final Rust link fails
  on `cpuinfo_x86_windows_init`. `x86` and `ARM64` are already fine.

## Patching

ONNX Runtime applies GNU patches to several dependencies. The pinned dependency
versions already contain some of those fixes, so `patch` exits with status 1 and
prints `Reversed (or previously applied) patch detected`. `tools/patch.cmd` and
`tools/patch.sh` treat exactly that case as success and return the original exit
code for every other failure.

ONNX Runtime's own `cmake/patches/onnx/onnx.patch` is normally applied by
FetchContent while it downloads ONNX. Both scripts supply ONNX through
`FETCHCONTENT_SOURCE_DIR_ONNX`, which skips that step, so they apply the patch
themselves with `--ignore-whitespace` (the patch was generated from a differently
indented copy of the sources). Some hunks are already merged into the ONNX
release and are skipped by `patch --forward`; the exit code is therefore
ignored, and the expected `.rej`/`.orig` files are deleted afterwards. The hunks
for `onnx/common/scoped_resource.h` change an API that the ONNX release solved
differently, so `patches/onnx-scoped-resource.h` (the known-good release header)
is copied back afterwards. A `.ocmem-patched` marker inside the ONNX source tree
keeps this from running again on every build.

## Adding a target

1. Add the triple to `target_info()` in `build-linux.sh` (Linux/Android) or to
   `:is_windows_target`/`:build_msvc` in `__03_build_onnxruntime_archives.cmd`
   (Windows), plus a toolchain file under `toolchains/` for a new Windows
   architecture.
2. Add a matching cross toolchain under `~/toolchains/<triple>` (the
   clang-cross layout used by `.cargo/config.toml`) or an NDK.
3. Add the target to `__02_update_clean_build.cmd`; `__03` parses its target
   list from that file.
4. Run `__03_build_onnxruntime_archives.cmd <triple>` and record the size in
   `../README-opencode-mem.md`.
