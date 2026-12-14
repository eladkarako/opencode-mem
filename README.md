# opencode-mem — Rust console edition

A console rebuild of [opencode-mem](https://github.com/tickernelz/opencode-mem):
persistent, searchable memory for AI coding agents, stored in local SQLite
shards. No TUI, no web UI, no background server.

The Windows binary is a single static executable: local embeddings run through
ONNX Runtime linked **into** the binary, so there is no `onnxruntime.dll` next to
it. The Linux binary links the same runtime statically as well; only the normal
system C/C++ runtime libraries remain. Model weights are downloaded once, on
first use, into the memory store's cache directory.

- [Quick start](#quick-start)
- [Build](#build)
- [Using it from OpenCode](#using-it-from-opencode)
- [Commands](#commands)
- [Configuration](#configuration)
- [Storage format](#storage-format)
- [Search behaviour](#search-behaviour)
- [Privacy](#privacy)
- [Exit codes](#exit-codes)
- [Architecture](#architecture)
- [Why the code looks like this](#why-the-code-looks-like-this)
- [Testing](#testing)
- [Troubleshooting](#troubleshooting)
- [Compatibility](#compatibility)

## Quick start

```sh
# 1. Build (local embeddings included; no DLL to ship)
cargo build --release

# 2. Create the store and download/initialize the local model once
./target/release/opencode-mem init
./target/release/opencode-mem warmup

# 3. Use it
./target/release/opencode-mem add "Shard scans use rayon" --tags rust,performance --type pattern
./target/release/opencode-mem search "parallel sqlite scanning" --limit 5
./target/release/opencode-mem list
```

Every command accepts `--json` for machine-readable output and `-v` for extra
diagnostics on stderr. `--help` prints the resolved environment values, the
compiled-in default and the effective value for every argument.

If you would rather not download a model, set `"embeddingModel": "builtin/hash"`
or run with `OPENCODE_MEM_EMBEDDING_MODEL=builtin/hash`. That backend is
deterministic and offline, but it is lexical rather than semantic.

## Build

```sh
cd rust
cargo build --release
```

Requirements: Rust 1.92+ (edition 2024; the vendored `ort-sys` requires it). On
Windows the MSVC toolchain is required because the bundled ONNX Runtime archive
is MSVC `/MT`.

For a cross build, `__vs_env.cmd <triple>` puts the matching Visual Studio
environment on the current shell (`vcvarsall x64`/`x86`/`x64_arm64`), and on
ARM64 also adds Visual Studio's clang to `PATH` with
`CC_aarch64_pc_windows_msvc=clang` (the `ring` crate needs it). `__01` and
`__02` call it before each Windows build; you can also run it yourself:

```bat
call __vs_env.cmd x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
```

<details>
<summary>What the default build links, and why there is no DLL</summary>

The default feature set is `local-embedding`, which pulls in `fastembed` and
`ort`/`ort-sys`. Upstream `ort-sys` downloads a prebuilt ONNX Runtime at build
time and links a dynamic library. This repository vendors a patched `ort-sys`
with no downloader and no shared-library path: it links the static archive for
the current target, one directory per triple:

```text
vendor/ort-sys-ocmem/onnxruntime/<target-triple>/onnxruntime.lib.7z    # Windows MSVC
vendor/ort-sys-ocmem/onnxruntime/<target-triple>/libonnxruntime.a.7z   # Linux and Android
```

Every target that `__02_update_clean_build.cmd` builds has an archive: the three
Windows MSVC targets, the five gnu Linux targets, the five musl targets and the
four Android ABIs. All are ONNX Runtime 1.31.1 static builds, stored as 7z so the
repository stays small; the sizes are in
[The prebuilt archives are compressed](#the-prebuilt-archives-are-compressed)
below. All of them are built from the ONNX Runtime 1.31.1 source by this project
with `__03_build_onnxruntime_archives.cmd` — nothing is downloaded from a
third-party release (see
[rebuilding the archives](#rebuilding-the-onnx-runtime-archives)). Because every
target has one, none of them needs `--no-default-features`; local embeddings are
available on all of them.

On the first build the vendored build script extracts the archive for the
current target into `target/.../out/onnxruntime-prebuilt/` and links that file.
Nothing is written to the source tree, and replacing an archive is picked up
automatically.

Because they are static archives, the linker copies the needed ORT code into the
executable. No ONNX Runtime DLL or `.so` is produced or required. On Linux the
archive is linked together with a **static** C++ runtime: `libstdc++.a` for gnu,
the musl toolchain's static C++ runtime for musl, and the NDK's `libc++_static`
(plus `libc++abi` and `libunwind`) for Android. Android binaries therefore do not
need `libc++_shared.so`, and glibc binaries do not link the host's
`libstdc++.so.6`, so they are not tied to the C++ runtime version of the
distribution that builds or runs them.

Windows archives are built with `onnxruntime_DISABLE_DEVICE_DISCOVERY=ON`. This
project only uses the CPU execution provider, so ONNX Runtime's GPU/NPU probing
would only add probe imports such as `dxgi.dll` to every executable. Disabled,
only the CPU device is reported.

Two Windows DLLs stay in the import table on purpose. `userenv.dll` comes from
`std::env::home_dir()` in `fastembed`, which is how the Hugging Face login token
is found for gated models; `dbghelp.dll` comes from ONNX Runtime's
`LoadLibrary` error messages and abseil's stack traces. Both are part of every
Windows installation, and dropping either would mean patching third-party
sources to remove diagnostics.

Three consequences:

1. `cargo build` downloads **no** ONNX Runtime binaries. Only model weights are
   downloaded later, by `fastembed`, on first embedding call.
2. The first build for a target unpacks its library (a few hundred MB, 1.1 GB
   for Windows ARM64) into `target/` and takes a few extra seconds (LZMA2
   decode). Rebuilds reuse the extracted file until the archive or the build
   script changes.
3. `.cargo/config.toml` adds `-C target-feature=+crt-static` for Windows MSVC.
   The prebuilt Windows archive is compiled with the static CRT (`/MT`); mixing
   it with Rust's default dynamic CRT (`/MD`) produces `LNK2005`
   duplicate-symbol errors. Static CRT on both sides fixes the link and also
   removes the VC++ redistributable dependency.

Verify with:

```sh
# Windows
dumpbin /dependents target/release/opencode-mem.exe

# Linux
ldd target/release/opencode-mem
```

The Windows list should contain only Windows system DLLs. There must be no
`onnxruntime.dll`, `vcruntime140.dll` or `msvcp140.dll`. The Linux list must
not contain `libonnxruntime.so` or `libstdc++.so.6`; `libgcc_s.so.1`, `libm.so.6`
and `libc.so.6` are the only C/C++ runtime libraries a glibc build needs.
</details>

<details>
<summary>Build without local embeddings</summary>

```sh
cargo build --release --no-default-features
```

This drops `fastembed` and the ONNX Runtime archive entirely. Remote embeddings
(`embeddingApiUrl`) and `builtin/hash` still work. The binary is much smaller
and links faster, at the cost of requiring a network endpoint or lexical-only
quality.
</details>

<details>
<summary>Other platforms</summary>

The static ONNX Runtime archives committed here cover every target in
`__02_update_clean_build.cmd`: Windows x64/x86/ARM64, Linux gnu and musl on
x86_64/i686/ARMv7/ARM64, and the four Android ABIs. macOS is not a target of
this project. On any other triple, either:

- build with `--no-default-features` and use a remote embedding endpoint or the
  builtin hash backend, or
- build the matching static archive with
  `__03_build_onnxruntime_archives.cmd` and place it under
  `vendor/ort-sys-ocmem/onnxruntime/<target-triple>/`.

The glibc, musl and Android archives are separate builds against their own C
libraries; a glibc archive cannot be used for a musl target, and vice versa.
Everything except the local ONNX backend is portable: SQLite is bundled,
`reqwest` uses rustls, and path handling avoids platform-specific assumptions.
</details>

<details>
<summary>Cross-compiling</summary>

`.cargo/config.toml` contains the author's WSL toolchain paths for Linux (glibc
and musl), Android, and the matching `CC_*`/`AR_*` environment variables. On a
different machine, edit or delete those `[target.*]` `linker`/`ar` entries and
the `CC_*`/`AR_*` variables; a plain host build needs none of them. If a path
does not exist, `cargo build --target ...` fails with "linker not found" before
any Rust code is compiled.

The Windows MSVC entries only add linker flags (`/OPT:REF`, `/OPT:ICF`,
`/LTCG`, `/DEBUG:NONE`, `+crt-static`) and work with a normal Visual Studio
installation.

Windows ARM64 needs the ARM64 MSVC tools and, because the `ring` crate used by
`rustls` insists on clang for that target, a clang installation. Visual Studio's
"LLVM (clang-cl)" component provides one under
`VC\Tools\Llvm\x64\bin`; add that directory to `PATH` for the build. A build in
a normal shell may also need
`CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_LINKER` pointing at
`...\VC\Tools\MSVC\<version>\bin\Hostx64\arm64\link.exe` when another `link.exe`
(such as the one installed by Git or Strawberry Perl) comes first in `PATH`.

Bundled ORT archives exist for every target in
`__02_update_clean_build.cmd`: the three Windows MSVC targets, the five glibc
targets, the five musl targets and the four Android ABIs. All 17 build with
default features, so local embeddings are available everywhere — there is no
`--no-default-features` target left.
</details>

<details>
<summary>The prebuilt archives are compressed</summary>

The static ONNX Runtime libraries are 88 MB (32-bit Linux) to 1,086 MB (Windows
ARM64) each. Committing them raw would bloat every clone and exceed GitHub's
100 MB per-file limit, so they are stored as 7z archives:

| Target | File | Compressed | Unpacked |
| --- | --- | --- | --- |
| `x86_64-pc-windows-msvc` | `onnxruntime.lib.7z` | 50,059,152 | 990,426,462 |
| `aarch64-pc-windows-msvc` | `onnxruntime.lib.7z` | 52,626,408 | 1,084,054,840 |
| `i686-pc-windows-msvc` | `onnxruntime.lib.7z` | 39,100,514 | 738,021,958 |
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

The vendored `ort-sys` build script decodes the archive with the pure-Rust
`sevenz-rust2` crate into `target/<triple>/<profile>/build/ort-sys-*/out`, then
links the extracted library. You do not need 7-Zip installed, and no LFS or
network access is involved. The extracted library (88 MB to 1.1 GB depending
on the target) accounts for most of the disk use; only the archive that matches
the current target is extracted. The sizes are indicative: replace or repack an
archive at any time. The build script only needs one `.7z` per target directory
and the static `onnxruntime.lib`/`libonnxruntime.a` inside it.
</details>

<details>
<summary>Rebuilding the ONNX Runtime archives</summary>

`__03_build_onnxruntime_archives.cmd` rebuilds the archives from source. It
downloads ONNX Runtime 1.31.1 and the ONNX and protoc releases pinned by that
source, builds one bundled static library per target, and replaces the matching
`.7z` file under `vendor/ort-sys-ocmem/onnxruntime/`. Windows targets are built
on Windows with the MSVC toolchain; Linux and Android targets are built in WSL
with the clang-cross toolchains and NDK that `.cargo/config.toml` already uses.

```cmd
:: every target that __02_update_clean_build.cmd builds
__03_build_onnxruntime_archives.cmd

:: selected targets
__03_build_onnxruntime_archives.cmd i686-pc-windows-msvc armv7-unknown-linux-gnueabihf

:: only download and patch the sources, then stop
__03_build_onnxruntime_archives.cmd --prepare
```

The target list is parsed out of `__02_update_clean_build.cmd`, so the two
scripts cannot drift. `--help` prints the resolved configuration, including the
defaults that the environment variables below override.

| Variable | Meaning |
| --- | --- |
| `OCMEM_ORT_VERSION` | ONNX Runtime tag to download (default `1.31.1`) |
| `OCMEM_ORT_SRC` | existing ONNX Runtime source tree to build instead of the release tarball |
| `OCMEM_ONNX_SRC` | existing ONNX source tree (default: the ONNX version pinned by the ORT source) |
| `OCMEM_PROTOC` | directory containing `bin\protoc.exe` (default: pinned protoc release) |
| `OCMEM_ORT_BUILD_ROOT` | Windows source and build trees (default `target\ort-build`) |
| `OCMEM_CROSS_ROOT` | WSL clang-cross toolchains (default `~/toolchains`) |
| `OCMEM_NDK` | Android NDK root in WSL (default `$OCMEM_CROSS_ROOT/android-ndk-r30`) |
| `OCMEM_JOBS` | parallel compile jobs (default: number of processors) |
| `OCMEM_KEEP_BUILD` | set to `1` to keep per-target build trees |
| `OCMEM_7Z` | path to `7z.exe` |
| `OCMEM_PATCH_EXE` | path to GNU `patch` |

`OCMEM_CROSS_ROOT`, `OCMEM_NDK` and the WSL overrides of `OCMEM_ORT_SRC` and
`OCMEM_ONNX_SRC` must be WSL paths, because they are used inside WSL. Raw
libraries are removed after packing; only the `.7z` archives are kept, so a
finished run leaves the tree ready to commit.

The recipe itself lives in `vendor/ort-sys-ocmem/prebuilt/`:
`static-lib/CMakeLists.txt` bundles ONNX Runtime and all of its static
dependencies into one library, the `toolchains/windows-*.cmake` files select
the MSVC architecture, and `build-linux.sh` builds one Linux or Android triple
inside WSL (it can also be used on its own). `prebuilt/README.md` documents the
compiler flags, the patching and how to add a target.
</details>

<details>
<summary>Release profile, allocator and Windows resources</summary>

`Cargo.toml` uses fat LTO, one codegen unit, `opt-level = 3`, `strip = true`,
`panic = "abort"` and no incremental compilation. The resulting binary is
self-contained; do not add `-C prefer-dynamic`, which would reintroduce a Rust
runtime DLL.

`mimalloc` is the global allocator on Windows and Linux (x86/x86_64/aarch64).
It is faster than the system allocator under the many small allocations SQLite,
Serde and tokenization produce.

`build.rs` embeds the icon (`resources/logos/app.ico`) and a Windows version-info
resource generated from `Cargo.toml` (name, description, repository, author,
version) plus `resources/app.manifest`. It is a no-op on non-Windows hosts.
`panic = "abort"` is compatible with the worker-thread design: ordinary errors
still return through `anyhow`, and a panic terminates the process instead of
unwinding across FFI boundaries.
</details>

## Using it from OpenCode

`install` and `uninstall` edit an OpenCode config file in place. They are
"soft": they add or remove one entry in the top-level `plugins` array and touch
nothing else.

```sh
# Default target: the global OpenCode config (~/.config/opencode/opencode.jsonc)
opencode-mem install

# A specific file or directory
opencode-mem install ./opencode.jsonc
opencode-mem install ./.opencode --dry-run

# Choose the plugin spec (also OPENCODE_MEM_PLUGIN_SPEC)
opencode-mem install --plugin opencode-mem@latest

# Remove it again
opencode-mem uninstall
```

<details>
<summary>How the JSONC edit preserves your file</summary>

Re-serializing the document with `serde_json` would destroy comments, blank
lines, key order, quote style and trailing commas. Instead:

1. a small scanner validates the document (balanced strings, arrays, objects;
   comments allowed) without building a tree;
2. it finds only the **top-level** `plugins` property, ignoring the same word in
   strings, comments or nested objects;
3. it records byte spans for the array elements and splices the new entry after
   the last one, reusing that element's indentation;
4. the edited text is parsed with `json5` before being written, so a scanner bug
   cannot corrupt the file.

An entry can be a bare string (`"opencode-mem"`) or an object with a
`package`/`name` field. Both forms are recognized, so `install` is idempotent
and `uninstall` removes the right entry. `--dry-run` performs every step except
the final write. A missing target file is created together with its parents.

Because `install` runs before the config is loaded, it still works when the
memory config is missing or invalid.
</details>

## Commands

### Memories

```sh
opencode-mem add "Use rayon for shard scans" --tags rust,performance --type pattern
opencode-mem add --file notes.txt --scope user
opencode-mem add --stdin --metadata '{"source":"import"}'
opencode-mem search "parallel shard scans" --limit 5 --threshold 0.7
opencode-mem list --scope all-projects --limit 20
opencode-mem get <id>
opencode-mem update <id> --content "corrected" --tags rust,rayon --pin
opencode-mem delete <id>              # move to trash
opencode-mem trash                    # list trashed memories
opencode-mem restore <id>
opencode-mem delete <id> --hard       # permanent
opencode-mem purge --older-than-days 30 --force
```

`--scope` is `project` (default), `user`, or `all-projects` (read-only for most
commands). Project identity comes from `.opencode-mem-project` when present,
otherwise Git; user identity comes from Git `user.email`/`user.name`, then the
`USER`/`USERNAME` environment variables. `--directory DIR` acts on another tree.

### Capture, profile, synthesis

```sh
opencode-mem capture --transcript session.json --dry-run
opencode-mem capture --pending --dry-run
opencode-mem profile show --context
opencode-mem profile learn --dry-run
opencode-mem profile history
opencode-mem dream --threshold 0.75 --apply
```

Capture and profile learning call the configured chat model. Without one, they
report a clear configuration error; they never invent a summary. `capture
--dry-run` previews the prompt/context without writing.

### Maintenance

```sh
opencode-mem dedup --threshold 0.9            # report only
opencode-mem dedup --threshold 0.9 --apply    # soft-delete duplicates
opencode-mem cleanup --retention-days 90 --apply
opencode-mem stats
opencode-mem shards
opencode-mem export --scope all-projects --output memories.json
opencode-mem import --input memories.json --overwrite
opencode-mem migrate                # validate shards
opencode-mem migrate --reembed      # recompute all vectors
opencode-mem reindex                # markdown backend
opencode-mem watch                  # markdown backend
opencode-mem config show
opencode-mem config init
opencode-mem warmup
```

`dream`, `dedup` and `cleanup` are dry-run until `--apply`. `purge` requires
`--force`.

## Configuration

The default config is `~/.config/opencode/opencode-mem.jsonc`. `--config PATH`
or `OPENCODE_MEM_CONFIG` overrides it. The file is JSONC (comments, trailing
commas and single quotes are accepted). A commented template is written on first
run.

```jsonc
{
  "storagePath": "~/.opencode-mem/data",
  "memoryBackend": "database",          // or "markdown"
  "markdownPath": "~/notes/memories",   // required for markdown backend

  // Local ONNX embeddings are the default; the model downloads on first use.
  "embeddingModel": "Xenova/nomic-embed-text-v1",
  // Offline lexical fallback (no model download): "builtin/hash".

  // Remote embeddings (OpenAI-compatible /embeddings endpoint).
  // Setting the URL switches to remote; the key is optional for local servers.
  // "embeddingApiUrl": "http://127.0.0.1:8080/v1",
  // "embeddingApiKey": "env://OPENAI_API_KEY",
  // "embeddingModel": "text-embedding-3-small",

  // LLM for capture, profiling and dreaming.
  // "memoryApiUrl": "https://api.openai.com/v1",
  // "memoryApiKey": "env://OPENAI_API_KEY",
  // "memoryModel": "gpt-4o-mini",

  "similarityThreshold": 0.6,
  "maxMemories": 10
}
```

<details>
<summary>Relative paths, secrets and overrides</summary>

**Relative paths.** Every path-like value (`storagePath`, `markdownPath`,
`cacheDir`, ...) may be relative. It resolves against the **config file's
directory**, not the process working directory. `~` expands to the home
directory. A relative `--config` path resolves against the current directory.
Paths are normalized lexically: they may not exist yet, symlinks are not
resolved, and Windows does not gain a `\\?\` prefix in JSON output.

**Secrets.** `embeddingApiKey` and `memoryApiKey` accept:

- `env://NAME` — read environment variable `NAME` (missing is an error);
- `file:///path/to/secret` — read the file and trim one trailing newline;
- a literal string.

`config show` always redacts non-empty secret values.

**Overrides.** `OPENCODE_MEM_EMBEDDING_MODEL` wins over `embeddingModel`;
`OPENCODE_MEM_STORAGE_DIR` wins over `storagePath`; `OPENCODE_MEM_DIRECTORY`
wins over the current working directory. The rest of the `OPENCODE_MEM_*`
variables rename or relocate storage pieces.

**Invalid config is fatal.** A missing config is fine (defaults are used), but a
file that exists and cannot be parsed exits with code 3. Silently ignoring a
typo in `storagePath` could create a second, empty memory store.
</details>

### Environment variables

Every on-disk name is backed by a constant in `paths.rs`, so it can be changed
without editing code. `--help` prints the compiled default and the effective
value for each one.

| Variable | Default | Purpose |
| --- | --- | --- |
| `OPENCODE_MEM_CONFIG` | unset | Explicit config file |
| `OPENCODE_MEM_CONFIG_DIR` | `~/.config/opencode` | Directory searched for the config |
| `OPENCODE_MEM_CONFIG_NAME` | `opencode-mem.jsonc` | Preferred config file name |
| `OPENCODE_MEM_CONFIG_FALLBACK_NAME` | `opencode-mem.json` | Fallback config name |
| `OPENCODE_MEM_DATA_DIR` | `~/.opencode-mem` | Base data directory |
| `OPENCODE_MEM_STORAGE_DIR` | `~/.opencode-mem/data` | Storage root |
| `OPENCODE_MEM_CACHE_DIR` | `<storage>/.cache` | Model cache |
| `OPENCODE_MEM_MARKDOWN_DIR` | unset | Markdown vault root |
| `OPENCODE_MEM_USERS_DIR` | `users` | User shard directory (single name) |
| `OPENCODE_MEM_PROJECTS_DIR` | `projects` | Project shard directory (single name) |
| `OPENCODE_MEM_METADATA_DB` | `metadata.db` | Shard registry (single name) |
| `OPENCODE_MEM_PROFILES_DB` | `user-profiles.db` | Profiles (single name) |
| `OPENCODE_MEM_PROMPTS_DB` | `user-prompts.db` | Pending prompts (single name) |
| `OPENCODE_MEM_PROJECT_MARKER` | `.opencode-mem-project` | Project root marker |
| `OPENCODE_MEM_MARKDOWN_EXT` | `md` | Markdown file extension |
| `OPENCODE_MEM_EXPORT_KIND` | `opencode-mem-export` | Export document `kind` |
| `OPENCODE_MEM_DIRECTORY` | current directory | Project identity directory |
| `OPENCODE_MEM_LOG_FILE` | disabled | Append diagnostics to this file |
| `OPENCODE_MEM_OPENCODE_CONFIG` | `~/.config/opencode/opencode.jsonc` | Default install target |
| `OPENCODE_MEM_PLUGIN_SPEC` | `opencode-mem` | Plugin entry written by `install` |
| `OPENCODE_MEM_EMBEDDING_MODEL` | `Xenova/nomic-embed-text-v1` | Overrides `embeddingModel` |

File/directory-name overrides must be a single name (no separators, no `..`).
Directory overrides accept `~` and absolute paths. Invalid overrides fail fast
with exit code 3.

<details>
<summary>Why a global registry instead of scattered <code>std::env::var</code> calls</summary>

Every variable is declared once in `paths::env` and listed in `paths::defaults`.
The same registry drives reading, validation and `--help`. This has three
benefits:

- a variable cannot exist in code but be missing from help;
- the help table and the actual lookup can never disagree;
- tests can inject a lookup function instead of mutating the process
  environment, which is unsafe from parallel test threads.

`PathSettings::from_lookup` is the test seam; production uses the real
environment.
</details>

## Storage format

```text
{storagePath}/metadata.db
{storagePath}/user-profiles.db
{storagePath}/user-prompts.db
{storagePath}/{projects|users}/{scope}_{hash16}_shard_{n}.db
{storagePath}/.cache/                       # downloaded model files
```

The layout is compatible with the TypeScript plugin, including table columns
and the vector format, so an existing store can be opened in place.

<details>
<summary>Shards, vectors and what is actually stored</summary>

**Shards.** Each project or user gets small SQLite files. A shard holds at most
`maxVectorsPerShard` rows (default 50 000); the next write creates
`_shard_1.db` and so on. Small files keep a scoped search from scanning
unrelated projects, make deletion cheap, and avoid one unbounded WAL.

**Registry.** `metadata.db` maps `(scope, scope_hash, shard_index)` to a
relative path and a cached row count. On open, the store also scans the two
scope directories and registers shard files missing from the registry. This is
what makes a store copied from another machine (or written by the TypeScript
build) work without an import step.

**Vectors.** A vector is a raw BLOB: consecutive IEEE-754 `f32` values in
little-endian order, four bytes each, with no header. Length divided by four is
the dimension. A malformed BLOB decodes to an empty vector and the row is
skipped instead of failing the search.

**Fingerprint.** `shard_metadata.embedding_config_fingerprint` stores seven
NUL-separated fields (model, pooling, query prefix, document prefix, task-prefix
flag, dtype, dimensions). Changing anything that affects vector meaning changes
the fingerprint; `search` warns, and `migrate --reembed` rewrites the vectors.

**Why there is no SQL vector search.** SQLite (as bundled) has no vector
extension here. Similarity is computed in Rust while scanning a shard, in
parallel with rayon. That is fast enough for the expected store sizes and keeps
the file format identical to the original.
</details>

<details>
<summary>Markdown backend</summary>

With `"memoryBackend": "markdown"`, each memory is a `.md` file with front
matter; SQLite is a rebuildable index. The relative path is stored in
`metadata.markdownRelPath` and validated on every access: absolute paths and
`..` are rejected, so a hand-edited database cannot make the program write
outside the vault. `reindex` rebuilds the index from files; `watch` re-indexes
on change. An empty or missing vault is an error, never a reason to delete the
index.
</details>

## Search behaviour

Search is hybrid:

```text
base   = 0.6 * content_similarity + 0.4 * max(tag_similarity, exact_tag_boost)
hybrid = max(base, 0.5 * content + 0.3 * tags + 0.2 * keyword)
```

- `content_similarity` is cosine similarity between the query and memory
  vectors, clamped to `0..=1`.
- Tag similarity uses the optional `tags_vector`; exact tag overlap adds a
  lexical boost even when vectors are close.
- The keyword term is substring-based over lowercased tokens, which breaks ties
  and matches identifiers like `connection_pool`.
- The `max` matters: with no usable tokens the keyword term is zero and would
  otherwise lower every score.

Default `similarityThreshold` is `0.6`. With `builtin/hash`, the CLI caps the
effective threshold at `0.30` unless `--threshold` is passed, because lexical
vectors rarely reach 0.6. Results are merged across shards, re-sorted and
truncated.

## Privacy

- `<private>...</private>` regions fail closed. Nested tags are tracked by
  depth; an unclosed tag redacts to the end of the text; a memory that is fully
  private is rejected with exit code 8 instead of storing `[REDACTED]`.
- Credentials are redacted before storage, embedding or LLM calls: GitHub,
  OpenAI, AWS, Slack and Google token shapes; `Bearer` tokens; `password=...`
  and `API_KEY: ...` assignments; whole PEM private-key blocks.
- Credential heuristics leave obvious placeholders (`YOUR_API_KEY`, `example`)
  readable, so documentation stays useful.
- `config show` redacts secret values.

This is best-effort, not a guarantee. Use `<private>` for anything that must
never be stored.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | success |
| `1` | generic/unexpected failure |
| `2` | usage error |
| `3` | configuration error |
| `4` | storage/database error |
| `5` | not found |
| `6` | network/LLM/embedding error |
| `7` | validation error |
| `8` | privacy error (content fully private) |

Errors are classified by walking the `anyhow` context chain: an explicit
`AppError` marker wins, otherwise known source types (`rusqlite`, `reqwest`,
`serde_json`, `io::NotFound`) map to the codes above. With `--json`, errors are
printed to stdout as `{"ok":false,"kind":"config","exitCode":3,"error":"..."}`.

## Architecture

```text
src/
  main.rs         entry point: parse, spawn worker, report
  lib.rs          library target and module map
  cli.rs          clap argument model only
  help.rs         runtime --help augmentation
  runtime.rs      command dispatch and output
  config.rs       JSONC config, secrets, storage setup
  paths.rs        env registry, path resolution, validation
  error.rs        exit codes and classification
  input.rs        stdin/metadata parsing, value validation
  render.rs       text/JSON rendering helpers
  logging.rs      optional OPENCODE_MEM_LOG_FILE logging
  privacy.rs      private-tag and credential redaction
  tags.rs         project/user identity and scope tags
  embedding.rs    remote, local ONNX, builtin hash embedders
  llm.rs          OpenAI-compatible + Anthropic chat client
  store/          SQLite schema, shards, vectors, profiles, prompts
  capture.rs      transcript capture and profile learning
  dream.rs        related-memory synthesis
  dedup.rs        near-duplicate detection
  cleanup.rs      retention cleanup
  markdown.rs     Markdown vault backend and watcher
  portability.rs  JSON export/import
  maintenance.rs  shard validation and re-embedding
tests/
  cli.rs          end-to-end command tests in isolated sandboxes
```

The crate is both a library (`opencode_mem`) and a binary (`opencode-mem`). The
library target exists so pure helpers have runnable rustdoc examples and so the
storage format can be reused/tested directly.

## Why the code looks like this

<details>
<summary>The worker thread</summary>

`main` parses arguments, then moves the parsed `Cli` into a named thread and
joins it. Argument parsing, `--help` rendering and error reporting stay on the
main thread. A panic in the worker becomes a clean `error[generic]` message with
exit code 1 instead of a raw Rust panic trace. Long ONNX or network calls cannot
interrupt clap while it is finishing output.

Rayon is used *inside* the worker for shard scans, embedding batches and
maintenance passes. The worker is then the only thread performing command logic;
rayon workers only do pure, bounded chunks.
</details>

<details>
<summary>Runtime <code>--help</code> injection</summary>

Clap's derive output is static, but storage and directory values are resolved at
startup. `help::augment` walks the command tree and replaces `after_help` with a
table of environment defaults/effective values, argument defaults/effective
values and the exit-code list. Global arguments are copied into every
subcommand table. The table is built from the same env registry used to read the
values, so help cannot drift from behaviour.
</details>

<details>
<summary>Lexical path resolution</summary>

Paths are normalized without `canonicalize`. This is deliberate:

- the target may not exist yet (`export --output new/dir/file.json`);
- symlinks are not resolved, so the path the user typed is the path reported
  back;
- Windows does not gain a `\\?\` extended-length prefix that would leak into
  JSON and into `git -C` arguments;
- `..` is cancelled lexically, including components that do not exist.

`require_file`/`require_dir` add existence and type checks with specific error
kinds, and `ensure_dir` refuses to treat an existing file as a directory.
</details>

<details>
<summary>Deterministic hash embedder</summary>

`builtin/hash` uses the hashing trick: SHA-256 of each token selects a bucket
(first 8 digest bytes) and a sign (one later bit); bigrams get half weight; the
vector is L2-normalized. It is stable across machines and versions, requires no
network or model, and is used by tests. It is not semantic: `car` and
`automobile` are unrelated.
</details>

<details>
<summary>Local embedding initialization</summary>

`fastembed` sessions are expensive to create and use an internal thread pool, so
the embedder keeps one session behind a `Mutex` and loads it lazily on the first
embedding call. `warmup` forces the load so download progress happens before a
long command. Remote embeddings, by contrast, are fanned out with `par_iter`.
Every vector is dimension-checked before storage; a mismatch is exit code 7 with
a message suggesting `embeddingDimensions` or `migrate --reembed`.
</details>

<details>
<summary>Static ONNX Runtime and static CRT</summary>

See [Build](#build). On Windows both vendored archives are `/MT`, Rust defaults
to `/MD`, so `.cargo/config.toml` forces `+crt-static` for Windows MSVC. Without
it the link fails with `LNK2005`. With it the executable has no third-party DLL
dependency.

On Linux the bundled glibc archives link into the executable, and the C++
runtime is linked statically as well; `ldd`/`readelf -d` show the normal system
libraries (`libgcc_s`, `libm`, `libc`) but no `libonnxruntime.so` and no
`libstdc++.so.6`. A musl target would need a separate archive built for musl.

Updates require replacing the archive under
`vendor/ort-sys-ocmem/onnxruntime/<target-triple>/` and, on Windows, keeping the
same CRT mode. `vendor/ort-sys-ocmem/README-opencode-mem.md` documents the
archive layout and the how-to.
</details>

<details>
<summary>Why a vendored <code>ort-sys</code></summary>

Upstream `ort-sys` downloads prebuilt binaries from `cdn.pyke.io`, which returns
403 on some networks and makes local-embedding builds fail before Rust code
compiles. The vendored copy has no downloader and no shared-library path at all:
it links the static `.7z` archive checked in under `onnxruntime/<target-triple>/`
and nothing else. It is renamed on disk to make the patch obvious but keeps the
package name `ort-sys` so `[patch.crates-io]` works. Details:
`vendor/ort-sys-ocmem/README-opencode-mem.md`.
</details>

<details>
<summary>SQLite pragmas and concurrency</summary>

Connections use WAL, `synchronous = NORMAL`, a 15-second busy timeout and
in-memory temp storage. WAL lets a search read while a write commits; the busy
timeout lets the plugin and the CLI interleave. Within a process, an `RwLock`
serializes mutations, a schema lock initializes each shard once, and a metadata
lock protects registry inserts (including the UNIQUE race).
</details>

<details>
<summary>Transcript capture limits</summary>

Tool output can be megabytes. Capture keeps at most 2 KiB per tool result and
16 KiB of tool evidence, inserts an explicit "outcomes in omitted text are
unknown" marker when truncating, and caps the number of tool calls. This stops
the model from inventing success it never saw. All text is sanitized before it
is sent or stored.
</details>

## Testing

```sh
cargo test                 # unit + integration tests
cargo test --doc           # rustdoc examples
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --check
```

The integration tests in `tests/cli.rs` run the real binary in a temporary
sandbox with `OPENCODE_MEM_EMBEDDING_MODEL=builtin/hash`, so they are offline,
fast and deterministic. Unit tests cover path rules, JSONC editing, redaction,
vectors, config parsing and error classification.

Local-embedding round-trips are exercised manually (or by `warmup` plus a
search) because they download model weights.

## Troubleshooting

<details>
<summary>LNK2005 duplicate symbol when building</summary>

`.cargo/config.toml` is missing or was overridden. The ORT archive uses `/MT`;
build with `+crt-static` for every Windows MSVC target. If you use a custom
target, copy the three `rustflags` blocks.
</details>

<details>
<summary>A stale <code>onnxruntime.dll</code> is next to the executable</summary>

The build never links a shared ONNX Runtime. The vendored build script extracts
the static `.7z` archive and links only `onnxruntime.lib`/`libonnxruntime.a`.
A DLL next to `opencode-mem.exe` is a leftover from an old dynamic build:
delete it, then `cargo clean -p ort-sys && cargo build --release`.
`dumpbin /dependents` must not list it.
</details>

<details>
<summary>Model download fails</summary>

Set a local OpenAI-compatible endpoint (`embeddingApiUrl`) or switch to
`builtin/hash`. The model cache lives under `<storage>/.cache`; it is not the
process working directory.
</details>

<details>
<summary>Search returns nothing</summary>

The default threshold is `0.6`, which a weak or mismatched model may never
reach. Try `--threshold 0.4`, or re-embed after changing `embeddingModel`
(`migrate --reembed`). With `builtin/hash`, the CLI already lowers the effective
default to `0.30`.
</details>

<details>
<summary>Wrong project or user identity</summary>

Add a `.opencode-mem-project` file at the intended project root (it wins over
Git detection), or pass `--directory`. User identity comes from Git config, then
`USER`/`USERNAME`; set `userEmailOverride`/`userNameOverride` to pin it.
</details>

## Compatibility

- Storage, schema, shard naming and vector encoding match the TypeScript plugin.
- The console build omits the plugin lifecycle, chat injection, TUI and web
  surfaces. It exposes the same storage/retrieval core as a CLI.
- Search scoring is a faithful port, including the hybrid blend and the
  `builtin/hash` threshold cap.
- Exports omit vectors and recompute them on import, so they move between
  embedding backends safely.

## License

MIT, matching the original project. Vendored components keep their own licenses;
see `vendor/ort-sys-ocmem/README-opencode-mem.md` and the upstream ONNX Runtime
repository for details.
