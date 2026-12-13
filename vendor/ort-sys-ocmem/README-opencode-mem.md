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

Static archives are included for the targets this project ships so those
platforms do not have to build ONNX Runtime from source. They are stored as 7z
files, which keeps the repository small and under GitHub's 100 MB per-file
limit:

| Target | File | Compressed | Unpacked | SHA-256 (7z) |
| --- | --- | --- | --- | --- |
| `x86_64-pc-windows-msvc` | `onnxruntime.lib.7z` | 25,002,389 | 375,761,114 | `379531a95babb00d3b94ac9c3d9f79dc53e0f0d44cbaa9b22bf9eeb5d0e7f3db` |
| `aarch64-pc-windows-msvc` | `onnxruntime.lib.7z` | 52,786,808 | 1,086,070,744 | `ca7e4fffb029e974f3f116dada9fadba3e01d1df87f9600e64ab636ecff96a63` |
| `x86_64-unknown-linux-gnu` | `libonnxruntime.a.7z` | 11,337,658 | 117,046,402 | `e00798399ebfcb5288fe7cde5fd7d868e864fe4eb7498a695ae3694dba04986b` |
| `aarch64-unknown-linux-gnu` | `libonnxruntime.a.7z` | 10,039,920 | 114,117,232 | `708c233724dd2e5e58c0327c568eae878a2745b8eeacd64c27c3461c912eb02b` |

Unpacked SHA-256 (for comparison with the upstream archives):

- Windows x64 `onnxruntime.lib`: `8b3e1b9d0369f32e376cbffeefad0835e34695e28502169e60851235992de11a`
- Windows ARM64 `onnxruntime.lib`: `ed73aebedfa21fa0298094cbd0530b41173685ac072c9d2ecddc9cf8bd2d470e`
- Linux x64 `libonnxruntime.a`: `8c70c2379f0c6cf3836a5ab618d3c69be946f03f4a9ef253664883863c638144`
- Linux ARM64 `libonnxruntime.a`: `028652dee0ceaed8be01e89053e1a327e496489caff57eaba65e8672a0db9f0e`

`build/local_prebuilt.rs` extracts the `.7z` with the pure-Rust
`sevenz-rust2` build-dependency into `OUT_DIR/onnxruntime-prebuilt/` and links
the result. No 7-Zip binary and no LFS are needed; the source tree is never
modified.

All are ONNX Runtime 1.31.1 static builds. The Linux archives and the Windows
x64 archive come from the Antinode-Audio release:

- Windows x64:
  <https://github.com/Antinode-Audio/onnxruntime-build/releases/download/v1.31.1/onnxruntime-win-x64-static_lib-1.31.1.zip>
- Linux x64:
  <https://github.com/Antinode-Audio/onnxruntime-build/releases/download/v1.31.1/onnxruntime-linux-x64-static_lib-1.31.1.tgz>
  (archive SHA-256 `b8640c3291c40e9b1521f342ba913d87eed72e936a8221fc506ad5c5490f7e83`)
- Linux ARM64:
  <https://github.com/Antinode-Audio/onnxruntime-build/releases/download/v1.31.1/onnxruntime-linux-aarch64-static_lib-1.31.1.tgz>
  (archive SHA-256 `10a58137e3e7b1ea7107e7654a4067acf11e3eba29da387375e3e10ed7e869e4`)

Antinode publishes no `win-arm64` asset, so the Windows ARM64 archive is built
by this project from the ONNX Runtime 1.31.1 source with the same
`bundle_static_library.cmake` wrapper: MSVC ARM64 Release, `--build_shared_lib
off`, `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded` (`/MT`). It is a single
`onnxruntime.lib` containing every component library, which is why it is larger
than the official x64 archive (1.09 GB before compression).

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

1. Download a matching **static** archive for the target triple.
2. Extract it and confirm it is static:
   - Windows: a small `.lib` (a few MB or less) with an accompanying `.dll` is
     an import library; the static one is hundreds of MB and has no DLL.
   - Linux: the archive contains `.o` members and no `libonnxruntime.so`.
3. Repack the single library into a `.7z` with the expected name:
   - Windows x64: `onnxruntime/x86_64-pc-windows-msvc/onnxruntime.lib.7z`
   - Windows ARM64: `onnxruntime/aarch64-pc-windows-msvc/onnxruntime.lib.7z`
   - Linux x64: `onnxruntime/x86_64-unknown-linux-gnu/libonnxruntime.a.7z`
   - Linux ARM64: `onnxruntime/aarch64-unknown-linux-gnu/libonnxruntime.a.7z`

   Run `7z` from inside the directory that holds the library, so the member
   name is the bare file name:

   ```sh
   cd onnxruntime/x86_64-pc-windows-msvc
   7z a -t7z -m0=lzma2 -mx=9 onnxruntime.lib.7z onnxruntime.lib

   cd ../aarch64-pc-windows-msvc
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

- The archives are platform-specific. Windows x64, Windows ARM64, Linux x86_64
  and Linux ARM64 (the Linux ones use glibc) are bundled. macOS, 32-bit, ARMv7
  and musl builds need their own static runtime, or must use
  `--no-default-features` (remote/builtin embeddings only).
- The Linux archives are linked with the system C++ runtime. That is expected
  for glibc targets; do not try to use them for a musl target, because the
  object code and C++ runtime do not match.
- `.cargo/config.toml` applies the static CRT to every Windows MSVC build in
  this workspace, including tests. That is intended.
- `sevenz-rust2` is a build-dependency of this vendored crate. It is pure Rust,
  so no 7-Zip installation is required on any platform. The first build for a
  target writes its extracted library (114 MB to 1.1 GB depending on the
  target) into `target/`.
- `target/*/onnxruntime.dll` files left over from earlier dynamic builds are
  stale; remove them if they reappear, because their presence can confuse manual
  dependency checks.
