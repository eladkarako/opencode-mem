#!/usr/bin/env bash
# Patch shim used by the ONNX Runtime source builds on Linux and in WSL.
#
# ONNX Runtime 1.31.1 pins dependency versions that already contain some of the
# fixes its cmake/patches directory applies. GNU patch then exits with status 1
# after printing "Reversed (or previously applied) patch detected". Treat that
# single case as success; real failures (a "FAILED" hunk) still fail.
#
# `--ignore-whitespace` matches how ONNX Runtime invokes patch itself: the ONNX
# patch was generated from a differently indented copy of the sources.
#
# Usage: point CMake at this file with -DPatch_EXECUTABLE=<path to this file>.
set -uo pipefail

PATCH_BIN=${OCMEM_PATCH_EXE:-/usr/bin/patch}
log=$(mktemp "${TMPDIR:-/tmp}/ocmem-patch.XXXXXX")
trap 'rm -f "$log"' EXIT

"$PATCH_BIN" --binary --ignore-whitespace --forward "$@" >"$log" 2>&1
rc=$?
cat "$log"

if [ "$rc" -eq 0 ]; then
    exit 0
fi
if grep -q 'FAILED' "$log"; then
    exit "$rc"
fi
if grep -q 'Reversed (or previously applied)' "$log"; then
    exit 0
fi
exit "$rc"
