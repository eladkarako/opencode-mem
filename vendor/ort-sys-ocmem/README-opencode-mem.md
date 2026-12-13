# ort-sys (opencode-mem vendored copy)

This directory is a vendored copy of the `ort-sys` crate from
[`pykeio/ort`](https://github.com/pykeio/ort), version `2.0.0-rc.15`
(MIT OR Apache-2.0). It is kept under the directory name `ort-sys-ocmem` so it
is obvious that it is a patched, in-tree dependency. The Cargo package name is
still `ort-sys`, because Cargo's `[patch.crates-io]` mechanism requires the
patched package to have the same name and version.

## Why it is vendored

Upstream `ort-sys` downloads prebuilt ONNX Runtime archives from
`https://cdn.pyke.io`. That CDN returns HTTP 403 in some networks, which makes
`cargo build` fail before any Rust code is compiled. This copy checks for local
binaries first and only falls back to the download path when none are found.

The check lives in `build/local_prebuilt.rs` and is called from `build/main.rs`.

## Bundled binaries

Static archives are included for every target in `__02_update_clean_build.cmd`,
so none of them has to build ONNX Runtime from source. They are stored as 7z
files, which keeps the repository small and under GitHub's 100 MB per-file
limit:

| Target | File | Compressed | Unpacked |
| --- | --- | --- | --- |
| `x86_64-pc-windows-msvc` | `onnxruntime.lib.7z` | 50,252,901 | 992,237,106 |
| `aarch64-pc-windows-msvc` | `onnxruntime.lib.7z` | 52,786,808 | 1,086,070,744 |
| `i686-pc-windows-msvc` | `onnxruntime.lib.7z` | 39,318,795 | 742,901,666 |
| `x86_64-unknown-linux-gnu` | `libonnxruntime.a.7z` | 9,916,431 | 104,719,358 |
| `aarch64-unknown-linux-gnu` | `libonnxruntime.a.7z` | 9,197,778 | 105,197,858 |
| `i686-unknown-linux-gnu` | `libonnxruntime.a.7z` | 10,200,695 | 87,784,208 |
| `armv7-unknown-linux-gnueabihf` | `libonnxruntime.a.7z` | 10,056,133 | 91,694,616 |
| `armv7-unknown-linux-gnueabi` | `libonnxruntime.a.7z` | 10,058,686 | 91,695,768 |
| `x86_64-unknown-linux-musl` | `libonnxruntime.a.7z` | 9,912,344 | 104,576,440 |
| `aarch64-unknown-linux-musl` | `libonnxruntime.a.7z` | 9,196,812 | 105,067,724 |
| `i686-unknown-linux-musl` | `libonnxruntime.a.7z` | 10,189,530 | 87,655,454 |
| `armv7-unknown-linux-musleabihf` | `libonnxruntime.a.7z` | 10,001,007 | 91,273,094 |
| `armv7-unknown-linux-musleabi` | `libonnxruntime.a.7z` | 10,000,666 | 91,271,782 |
| `aarch64-linux-android` | `libonnxruntime.a.7z` | 10,028,470 | 124,373,406 |
| `x86_64-linux-android` | `libonnxruntime.a.7z` | 10,680,865 | 123,176,672 |
| `armv7-linux-androideabi` | `libonnxruntime.a.7z` | 11,516,592 | 111,124,150 |
| `i686-linux-android` | `libonnxruntime.a.7z` | 10,966,666 | 100,748,568 |

That covers the whole build matrix, so every target uses local embeddings by
default.

`build/local_prebuilt.rs` extracts the `.7z` with the pure-Rust
`sevenz-rust2` build-dependency into `OUT_DIR/onnxruntime-prebuilt/` and links
the result. No 7-Zip binary and no LFS are needed; the source tree is never
modified. Sizes are indicative — the archives can be replaced or repacked at any
time, and the build script only cares about the file name inside the archive.

All are ONNX Runtime 1.31.1 static builds with the same recipe: Release,
`--build_shared_lib off`, one bundled library containing every ONNX Runtime
component (see `prebuilt/README.md`). Every archive is built by this project from
the ONNX Runtime 1.31.1 source with the vendored wrapper, so any of them can be
reproduced or updated with `__03_build_onnxruntime_archives.cmd`. MSVC builds use
the static CRT (`/MT`, `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`). The Windows
libraries are far larger than the ELF ones because MSVC emits a separate code
section per template instantiation and does not support `--gc-sections`-style
section merging as aggressively; that is normal and the linker still discards
everything unused.

There is intentionally **no DLL** and no `.so` in these directories. The linker
copies only the required ORT objects into the executable, so the binary has no
`onnxruntime` runtime dependency on any platform.

### Why the Windows static CRT is required

The Windows archives are compiled with `/MT`. Rust normally links the dynamic
MSVC CRT (`/MD`). Mixing the two duplicates CRT symbols and fails at link time
with `LNK2005` (`operator new`, `free`, `_CrtDbgReport`, ...).

`rust/.cargo/config.toml` therefore sets:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

The same block exists for `aarch64-pc-windows-msvc` and `i686-pc-windows-msvc`.
Do not remove it while using this archive. As a side benefit, the resulting
binary does not need the VC++ redistributable.

A dynamic ONNX Runtime can still be used instead: place
`onnxruntime.dll` (and its import `.lib`) in a local directory and point
`OPENCODE_MEM_ORT_LIB_PATH` at it. In that case `crt-static` is not required by
ORT, but the config file still applies it to the whole build.

## How discovery works

`build/local_prebuilt.rs` checks, in order:

1. the directory named by `OPENCODE_MEM_ORT_LIB_PATH` (or `OCMEM_ORT_LIB_PATH`);
2. `onnxruntime/<target-triple>/`;
3. `onnxruntime/<target-triple>/lib/`.

The first directory containing `onnxruntime.lib`, `libonnxruntime.a`,
`onnxruntime.dll`, `libonnxruntime.so*` or `libonnxruntime.dylib*` wins. If the
directory instead contains a `.7z` file, that archive is extracted into
`OUT_DIR` and the extracted directory is used.

If the directory contains a shared library (`.dll`, `.so`, `.dylib`), the build
switches to dynamic linking and (with the `copy-dylibs` feature) copies the
runtime next to the executable. If it contains only a static `.lib`/`.a`, the
upstream static-linking path is used.

If nothing is found, the original download path still runs, so this patch does
not break normal upstream use.

## Updating ONNX Runtime

The supported way to update the archives is the source-build script in the
repository root:

```cmd
__03_build_onnxruntime_archives.cmd                  :: every target
__03_build_onnxruntime_archives.cmd x86_64-pc-windows-msvc
OCMEM_ORT_VERSION=1.32.0 __03_build_onnxruntime_archives.cmd --prepare
```

It downloads the ONNX Runtime release plus the ONNX and protoc versions pinned
by that release, applies ONNX Runtime's dependency and ONNX patches, configures
one build per target with `prebuilt/static-lib/CMakeLists.txt`, bundles every
ONNX Runtime component into a single archive, strips it, and compresses it to
the `.7z` next to the old one (the raw library is deleted). MSVC targets are
built on Windows; Linux and Android targets are built in WSL with the clang-cross
toolchains and the NDK that `.cargo/config.toml` already uses. On a full run each
target re-fetches and rebuilds its dependencies, so expect roughly 15–25 minutes
per target. Afterwards update the table above (sizes) and the equivalent table in
the repository README.

`prebuilt/README.md` documents the exact recipe, the per-target compiler flags,
and how to add a target.

To do it by hand, or to use an archive built elsewhere:

1. Obtain a matching **static** archive for the target triple.
2. Extract it and confirm it is static:
   - Windows: a small `.lib` (a few MB or less) with an accompanying `.dll` is
     an import library; the static one is hundreds of MB and has no DLL.
   - Linux/Android: the archive contains `.o` members and no
     `libonnxruntime.so`.
3. Repack the single library into a `.7z` with the expected name:
   - Windows targets: `onnxruntime/<target-triple>/onnxruntime.lib.7z`
   - Linux/Android targets: `onnxruntime/<target-triple>/libonnxruntime.a.7z`

   Run `7z` from inside the directory that holds the library, so the member
   name is the bare file name:

   ```sh
   cd onnxruntime/x86_64-pc-windows-msvc
   7z a -t7z -m0=lzma2 -mx=9 onnxruntime.lib.7z onnxruntime.lib

   cd ../x86_64-unknown-linux-gnu
   7z a -t7z -m0=lzma2 -mx=9 libonnxruntime.a.7z libonnxruntime.a
   ```

   The archive must contain the library at its root. The build script also
   tolerates a single wrapped top-level directory, but not a deep path, so
   avoid packing with a `vendor/...` prefix.
4. Windows only: confirm the CRT mode is still `/MT`. If the vendor switches to
   `/MD`, remove or adjust `+crt-static`; otherwise the link fails with
   `LNK2005` again.
5. Rebuild from a clean `ort-sys` and verify no dynamic runtime is referenced:

   ```sh
   cargo clean -p ort-sys
   cargo build --release

   # Windows
   dumpbin /dependents target/release/opencode-mem.exe

   # Linux
   ldd target/release/opencode-mem
   ```

   Windows: the list must not contain `onnxruntime.dll`, `vcruntime140.dll` or
   `msvcp140.dll`.
   Linux: the list must not contain `libonnxruntime.so`. It may still contain
   `libstdc++.so.6`, `libgcc_s.so.1`, `libm.so.6` and `libc.so.6`, which are
   normal system libraries on glibc distributions.

6. Run a local-embedding smoke test (`warmup`, then `add`/`search`).

The build script prints `cargo:rerun-if-changed` for the archive, so replacing
it triggers a fresh extraction. `cargo clean -p ort-sys` also removes the
extracted copy from `OUT_DIR`.

To use a different runtime without replacing the file, set
`OPENCODE_MEM_ORT_LIB_PATH` to a directory with raw libraries or a `.7z`.

## Licensing

- ONNX Runtime is MIT licensed. See the upstream repository for its license and
  third-party notices: <https://github.com/microsoft/onnxruntime>.
- The `ort`/`ort-sys` bindings are MIT OR Apache-2.0.
- This vendored directory keeps the upstream license files where present; the
  local patch itself is part of `opencode-mem` (MIT).

## Notes

- Every target in `__02_update_clean_build.cmd` has an archive: Windows
  x64/x86/ARM64, Linux gnu and musl on x86_64/i686/ARMv7/ARM64, and the four
  Android ABIs. None of them is built with `--no-default-features`. macOS and
  other triples are not targets of this project.
- The Linux gnu archives are linked with a static `libstdc++`, the musl archives
  with the musl toolchain's static C++ runtime, and the Android archives with the
  NDK's `libc++_static` (plus `libc++abi` and `libunwind`). No C++ shared library
  is needed at run time on any of them. Static `libstdc++` also frees the glibc
  binaries from the host's `libstdc++.so.6` version: ONNX Runtime formats log
  timestamps with `std::chrono`'s `operator<<`, which GCC 15 implements through
  `std::format` (`GLIBCXX_3.4.36`), so a dynamic link would raise the minimum
  libstdc++ version far beyond what most distributions ship.
- ONNX Runtime itself requires NEON on 32-bit ARM, so the
  `armv7-unknown-linux-*-eabi` (soft-float) archives are compiled with
  `-mfloat-abi=softfp` and require NEON hardware. The `eabihf` and Android
  ARMv7 archives require it as well.
- `.cargo/config.toml` applies the static CRT to every Windows MSVC build in
  this workspace, including tests. That is intended.
- `sevenz-rust2` is a build-dependency of this vendored crate. It is pure Rust,
  so no 7-Zip installation is required on any platform. The first build for a
  target writes its extracted library (tens of MB to 1.1 GB depending on the
  target) into `target/`.
- `target/*/onnxruntime.dll` files left over from earlier dynamic builds are
  stale; remove them if they reappear, because their presence can confuse manual
  dependency checks.
