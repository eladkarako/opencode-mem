#!/usr/bin/env bash
#
# Builds the single-file static ONNX Runtime archive for one Linux or Android
# target triple. Called by __03_build_onnxruntime_archives.cmd, but usable on
# its own:
#
#   bash vendor/ort-sys-ocmem/prebuilt/build-linux.sh --prepare
#   bash vendor/ort-sys-ocmem/prebuilt/build-linux.sh x86_64-unknown-linux-musl
#
# The result is a `libonnxruntime.a` with debug info stripped, written to
# <repo>/vendor/ort-sys-ocmem/onnxruntime/<target-triple>/. The Windows
# orchestrator compresses it to `libonnxruntime.a.7z` and deletes the raw file.
#
# Environment (all optional):
#   OCMEM_ORT_VERSION      ONNX Runtime tag to build             (default 1.31.1)
#   OCMEM_ORT_SRC          existing ONNX Runtime source tree to use instead of
#                          downloading the release tarball
#   OCMEM_ONNX_SRC         existing ONNX source tree             (default: pinned release)
#   OCMEM_ORT_BUILD_ROOT   source and build trees                (default ~/ocmem-ort-build)
#   OCMEM_CROSS_ROOT       clang-cross toolchains                (default ~/toolchains)
#   OCMEM_NDK              Android NDK root                      (default $OCMEM_CROSS_ROOT/android-ndk-r30)
#   OCMEM_JOBS             parallel compile jobs                 (default: nproc)
#   OCMEM_ARCHIVE_OUT      output directory for libonnxruntime.a (default <repo>/vendor/ort-sys-ocmem/onnxruntime)
#   OCMEM_KEEP_BUILD       set to 1 to keep the per-target build tree
#
# Supported triples: the Linux gnu/musl triples and the Android triples listed
# in __02_update_clean_build.cmd.

set -uo pipefail

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$script_dir/../../.." && pwd)

ORT_VERSION=${OCMEM_ORT_VERSION:-1.31.1}
BUILD_ROOT=${OCMEM_ORT_BUILD_ROOT:-$HOME/ocmem-ort-build}
CROSS_ROOT=${OCMEM_CROSS_ROOT:-$HOME/toolchains}
NDK=${OCMEM_NDK:-$CROSS_ROOT/android-ndk-r30}
JOBS=${OCMEM_JOBS:-$(nproc)}
OUT_DIR=${OCMEM_ARCHIVE_OUT:-$repo_root/vendor/ort-sys-ocmem/onnxruntime}
KEEP_BUILD=${OCMEM_KEEP_BUILD:-0}

ORT_URL="https://github.com/microsoft/onnxruntime/archive/refs/tags/v$ORT_VERSION.tar.gz"
SRC_ROOT="$BUILD_ROOT/src"
ort_src="$SRC_ROOT/onnxruntime-$ORT_VERSION"

log() { printf '\n==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# GNU patch shim. Copied out of the repository because the Windows filesystem is
# mounted without the execute bit in some WSL configurations. Always refreshed so
# an updated shim takes effect.
patch_shim() {
    local shim="$BUILD_ROOT/tools/patch.sh"
    mkdir -p "$BUILD_ROOT/tools"
    cp "$script_dir/tools/patch.sh" "$shim" || die "cannot copy the patch shim"
    chmod +x "$shim"
    printf '%s\n' "$shim"
}

download() {
    local url=$1 out=$2
    if [ ! -s "$out" ]; then
        log "downloading $url"
        curl -fL --retry 3 --retry-delay 2 -o "$out" "$url" || die "failed to download $url"
    fi
}

# Prints the URL of a dependency from onnxruntime/cmake/deps.txt.
dep_url() {
    local name=$1
    sed -n "s#^$name;\([^;]*\);.*#\1#p" "$ort_src/cmake/deps.txt" | head -n 1
}

prepare() {
    mkdir -p "$SRC_ROOT"

    if [ -n "${OCMEM_ORT_SRC:-}" ]; then
        [ -f "$OCMEM_ORT_SRC/cmake/deps.txt" ] || die "OCMEM_ORT_SRC=$OCMEM_ORT_SRC is not an ONNX Runtime source tree"
        ort_src=$OCMEM_ORT_SRC
        log "using ONNX Runtime source tree $ort_src"
    elif [ ! -d "$ort_src" ]; then
        download "$ORT_URL" "$SRC_ROOT/onnxruntime-$ORT_VERSION.tar.gz"
        log "extracting ONNX Runtime $ORT_VERSION"
        tar -xzf "$SRC_ROOT/onnxruntime-$ORT_VERSION.tar.gz" -C "$SRC_ROOT" \
            || die "failed to extract ONNX Runtime"
    fi

    local onnx_url onnx_version
    if [ -n "${OCMEM_ONNX_SRC:-}" ]; then
        onnx_src=$OCMEM_ONNX_SRC
        [ -d "$onnx_src/onnx" ] || die "OCMEM_ONNX_SRC=$onnx_src is not an ONNX source tree"
    else
        onnx_url=$(dep_url onnx)
        [ -n "$onnx_url" ] || die "cannot find the onnx dependency in $ort_src/cmake/deps.txt"
        onnx_version=$(basename "$onnx_url" | sed -E 's/\.(zip|tar\.gz)$//; s/^v//')
        onnx_src="$SRC_ROOT/onnx-$onnx_version"
    fi

    if [ ! -d "$onnx_src" ]; then
        log "downloading ONNX $onnx_version"
        download "https://github.com/onnx/onnx/archive/refs/tags/v$onnx_version.tar.gz" \
            "$SRC_ROOT/onnx-$onnx_version.tar.gz"
        tar -xzf "$SRC_ROOT/onnx-$onnx_version.tar.gz" -C "$SRC_ROOT" || die "failed to extract ONNX"
    fi

    # ONNX Runtime normally applies this patch itself while fetching ONNX. A
    # supplied source tree skips FetchContent, so apply it here. The marker keeps
    # the patch from being re-applied on every run.
    if [ ! -f "$onnx_src/.ocmem-patched" ]; then
        log "applying ONNX Runtime's ONNX patch"
        # A few hunks are already merged into the ONNX release, so the exit
        # status is not meaningful for this patch.
        ( cd "$onnx_src" && "$(patch_shim)" -p1 --forward \
            < "$ort_src/cmake/patches/onnx/onnx.patch" ) || true
        # The hunk for onnx/common/scoped_resource.h changes the API in a way the
        # release header already solved differently. Restore the release version
        # so a partially applied patch cannot break the build.
        cp "$script_dir/patches/onnx-scoped-resource.h" "$onnx_src/onnx/common/scoped_resource.h" \
            || die "cannot restore onnx/common/scoped_resource.h"
        # Rejected hunks are expected for this patch; do not leave the reject
        # files in the source tree.
        find "$onnx_src" -type f \( -name '*.rej' -o -name '*.orig' \) -delete
        : > "$onnx_src/.ocmem-patched"
    fi

    local protobuf_url protobuf_version
    protobuf_url=$(dep_url protobuf)
    protobuf_version=$(printf '%s\n' "$protobuf_url" | sed -nE 's#.*/v([0-9]+(\.[0-9]+)*)/.*#\1#p')
    [ -n "$protobuf_version" ] || die "cannot find the protobuf version in deps.txt ($protobuf_url)"
    protoc_dir="$SRC_ROOT/protoc-$protobuf_version-linux-x86_64"

    if [ ! -x "$protoc_dir/bin/protoc" ]; then
        log "downloading protoc $protobuf_version (host tool)"
        download "https://github.com/protocolbuffers/protobuf/releases/download/v$protobuf_version/protoc-$protobuf_version-linux-x86_64.zip" \
            "$SRC_ROOT/protoc-$protobuf_version.zip"
        mkdir -p "$protoc_dir"
        unzip -q -o "$SRC_ROOT/protoc-$protobuf_version.zip" -d "$protoc_dir" || die "failed to extract protoc"
    fi

    printf 'ORT source:    %s\nONNX source:   %s\nprotoc (host): %s\n' \
        "$ort_src" "$onnx_src" "$protoc_dir/bin/protoc"
}

# triple -> "kind|processor|ndk-abi|extra-cflags|extra-cxxflags"
#
# Notes on the per-target flags:
#
# -msse2            MLAS compiles SSE intrinsics unconditionally on x86; without
#                   it a 32-bit build fails with "always_inline function
#                   '_mm_load_ss' requires target feature 'sse'".
# -mfloat-abi=...   ONNX Runtime enables NEON for every 32-bit ARM target, so a
#                   soft-float ABI is rejected (NEON intrinsics need hardware
#                   float). `softfp` keeps the Rust side's soft-float calling
#                   convention while allowing the archive to use VFP/NEON.
# -include cstdint  The musl toolchain's libstdc++ does not pull <cstdint> in
#                   transitively, and onnxruntime/core/framework/tensor_shape.h
#                   relies on that. Harmless everywhere else, so it is limited
#                   to the musl targets to keep the diffs small.
#                   C++ only: <cstdint> does not exist in C mode.
target_info() {
    case "$1" in
        aarch64-unknown-linux-gnu)      echo "gnu|aarch64|||" ;;
        i686-unknown-linux-gnu)         echo "gnu|i686||-msse2|" ;;
        x86_64-unknown-linux-gnu)       echo "gnu|x86_64|||" ;;
        armv7-unknown-linux-gnueabi)    echo "gnu|armv7||-mfloat-abi=softfp|" ;;
        armv7-unknown-linux-gnueabihf)  echo "gnu|armv7|||" ;;
        aarch64-unknown-linux-musl)     echo "gnu|aarch64|||-include cstdint" ;;
        i686-unknown-linux-musl)        echo "gnu|i686||-msse2|-include cstdint" ;;
        x86_64-unknown-linux-musl)      echo "gnu|x86_64|||-include cstdint" ;;
        armv7-unknown-linux-musleabi)   echo "gnu|armv7||-mfloat-abi=softfp|-include cstdint" ;;
        armv7-unknown-linux-musleabihf) echo "gnu|armv7|||-include cstdint" ;;
        aarch64-linux-android)          echo "android|aarch64|arm64-v8a||" ;;
        i686-linux-android)             echo "android|i686|x86||" ;;
        x86_64-linux-android)           echo "android|x86_64|x86_64||" ;;
        armv7-linux-androideabi)        echo "android|armv7|armeabi-v7a||" ;;
        *) return 1 ;;
    esac
}

write_toolchain() {
    local triple=$1 processor=$2 extra=$3 extra_cxx=$4 dir="$BUILD_ROOT/toolchains/$triple.cmake"
    mkdir -p "$(dirname "$dir")"
    cat > "$dir" <<EOF
# Generated by build-linux.sh for $triple.
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR $processor)

set(CMAKE_C_COMPILER   $CROSS_ROOT/$triple/bin/$triple-clang)
set(CMAKE_CXX_COMPILER $CROSS_ROOT/$triple/bin/$triple-clang++)
set(CMAKE_AR           $CROSS_ROOT/$triple/bin/$triple-ar)
set(CMAKE_RANLIB       $CROSS_ROOT/$triple/bin/$triple-ranlib)
set(CMAKE_STRIP        $CROSS_ROOT/$triple/bin/$triple-strip)

set(CMAKE_C_FLAGS_INIT   "$extra")
set(CMAKE_CXX_FLAGS_INIT "$extra $extra_cxx")

set(CMAKE_FIND_ROOT_PATH $CROSS_ROOT/$triple/$triple/sysroot)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
EOF
    echo "$dir"
}

build_target() {
    local triple=$1 info kind processor abi extra extra_cxx
    info=$(target_info "$triple") || die "unsupported target '$triple'"
    kind=${info%%|*}
    rest=${info#*|}
    processor=${rest%%|*}
    rest=${rest#*|}
    abi=${rest%%|*}
    rest=${rest#*|}
    extra=${rest%%|*}
    extra_cxx=${rest#*|}

    prepare

    local build_dir="$BUILD_ROOT/build/$triple"
    local toolchain_args=()
    if [ "$kind" = android ]; then
        [ -f "$NDK/build/cmake/android.toolchain.cmake" ] || die "Android NDK not found at $NDK"
        toolchain_args=(
            -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake"
            -DANDROID_ABI="$abi"
            -DANDROID_PLATFORM=android-21
            -DANDROID_STL=c++_static
        )
        [ -n "$extra" ] && toolchain_args+=(-DCMAKE_C_FLAGS="$extra")
        [ -n "$extra_cxx" ] && toolchain_args+=(-DCMAKE_CXX_FLAGS="$extra_cxx")
    else
        [ -d "$CROSS_ROOT/$triple" ] || die "cross toolchain not found: $CROSS_ROOT/$triple"
        toolchain_args=(-DCMAKE_TOOLCHAIN_FILE="$(write_toolchain "$triple" "$processor" "$extra" "$extra_cxx")")
    fi

    # A stale build tree would keep the previous compiler flags, and the
    # generated toolchain files change between runs.
    if [ "$KEEP_BUILD" != 1 ]; then
        rm -rf "$build_dir"
    fi

    log "configuring ONNX Runtime for $triple"
    cmake -G Ninja -S "$script_dir/static-lib" -B "$build_dir" \
        -DCMAKE_BUILD_TYPE=Release \
        "${toolchain_args[@]}" \
        -DONNXRUNTIME_SOURCE_DIR="$ort_src" \
        -DFETCHCONTENT_SOURCE_DIR_ONNX="$onnx_src" \
        -DONNX_CUSTOM_PROTOC_EXECUTABLE="$protoc_dir/bin/protoc" \
        -DFLATBUFFERS_BUILD_FLATC=OFF \
        -DPatch_EXECUTABLE="$(patch_shim)" \
        -DCMAKE_TLS_VERIFY=OFF \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        || die "configure failed for $triple"

    log "building ONNX Runtime for $triple (jobs: $JOBS)"
    cmake --build "$build_dir" --parallel "$JOBS" || die "build failed for $triple"

    local lib="$build_dir/libonnxruntime_static_lib.a"
    [ -f "$lib" ] || die "expected $lib was not produced"

    local strip="$CROSS_ROOT/$triple/bin/$triple-strip"
    if [ "$kind" = android ]; then
        strip="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip"
    fi
    if [ -x "$strip" ]; then
        log "stripping debug info from $lib"
        "$strip" -g "$lib" || printf 'warning: strip failed, keeping the unstripped archive\n' >&2
    fi

    mkdir -p "$OUT_DIR/$triple"
    cp "$lib" "$OUT_DIR/$triple/libonnxruntime.a"
    printf '%s  %s bytes  %s\n' "$triple" "$(stat -c %s "$OUT_DIR/$triple/libonnxruntime.a")" \
        "$(sha256sum "$OUT_DIR/$triple/libonnxruntime.a" | cut -d' ' -f1)"

    if [ "$KEEP_BUILD" != 1 ]; then
        rm -rf "$build_dir"
    fi
}

main() {
    if [ $# -eq 0 ] || [ "$1" = "--help" ] || [ "$1" = "-h" ]; then
        awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
        exit 0
    fi
    if [ "$1" = "--prepare" ]; then
        prepare
        exit 0
    fi
    local triple
    for triple in "$@"; do
        build_target "$triple"
    done
}

main "$@"
