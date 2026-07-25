#!/bin/sh
# scripts/build-face-detector.sh
#
# Compiles src-tauri/swift-vision/face-detector.swift into a universal
# (arm64 + x86_64) macOS binary and installs it at
# src-tauri/binaries/face-detector, which is where path_resolver::resolve_bin
# and tauri.conf.json's bundle.resources both expect it.
#
# The binary previously committed to the repo was a plain arm64-only Mach-O
# with nothing that rebuilt it from source, so it could silently drift from
# face-detector.swift. This script is the single source of truth for
# producing it going forward — run it whenever face-detector.swift changes,
# and before packaging a release (fetch-binaries.sh does not touch this file).
#
# Usage:
#   ./scripts/build-face-detector.sh
#
# Exits non-zero (without touching the install destination) if swiftc/the
# macOS SDK are unavailable, if either architecture slice fails to compile, or
# if the resulting universal binary fails a basic smoke test.

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
SRC="${REPO_ROOT}/src-tauri/swift-vision/face-detector.swift"
BIN_DIR="${REPO_ROOT}/src-tauri/binaries"
DEST="${BIN_DIR}/face-detector"
WORK_DIR=$(mktemp -d "${TMPDIR:-/tmp}/onion-clip-face-detector.XXXXXX")

cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM

log() {
  printf '==> %s\n' "$1"
}

fail() {
  printf 'error: %s\n' "$1" >&2
  exit 1
}

[ -f "$SRC" ] || fail "source file not found: ${SRC}"

command -v swiftc >/dev/null 2>&1 \
  || fail "swiftc not found. Install Xcode or the Xcode Command Line Tools (xcode-select --install)."

log "Using $(swiftc --version 2>&1 | head -n 1)"

mkdir -p "$BIN_DIR"

arm64_bin="${WORK_DIR}/face-detector-arm64"
x86_64_bin="${WORK_DIR}/face-detector-x86_64"

log "Compiling arm64 slice (-target arm64-apple-macos11)"
if ! swiftc -target arm64-apple-macos11 -O "$SRC" -o "$arm64_bin" 2>"${WORK_DIR}/arm64.log"; then
  cat "${WORK_DIR}/arm64.log" >&2
  fail "swiftc failed to build the arm64 slice. This usually means the macOS SDK for arm64-apple-macos11 is unavailable in the active toolchain."
fi

log "Compiling x86_64 slice (-target x86_64-apple-macos11)"
if ! swiftc -target x86_64-apple-macos11 -O "$SRC" -o "$x86_64_bin" 2>"${WORK_DIR}/x86_64.log"; then
  cat "${WORK_DIR}/x86_64.log" >&2
  fail "swiftc failed to build the x86_64 slice. This usually means the macOS SDK for x86_64-apple-macos11 is unavailable in the active toolchain."
fi

[ -x "$arm64_bin" ] || fail "arm64 slice did not produce an executable"
[ -x "$x86_64_bin" ] || fail "x86_64 slice did not produce an executable"

log "Combining slices with lipo -create"
universal_bin="${WORK_DIR}/face-detector-universal"
command -v lipo >/dev/null 2>&1 || fail "lipo not found (expected as part of Xcode Command Line Tools)"
lipo -create -output "$universal_bin" "$arm64_bin" "$x86_64_bin" \
  || fail "lipo failed to combine the arm64 and x86_64 slices"

chmod +x "$universal_bin"

log "Verifying universal binary architectures"
lipo_info=$(lipo -info "$universal_bin") || fail "lipo -info failed on the built binary"
case "$lipo_info" in
  *arm64*x86_64*|*x86_64*arm64*) ;;
  *) fail "built binary is not a universal arm64+x86_64 image: ${lipo_info}" ;;
esac
log "${lipo_info}"

log "Smoke-testing the binary (expects a usage error with no arguments, not a crash)"
# face-detector prints a JSON usage error and exits 1 when called with no
# image path; that is success for this smoke test. Anything else (e.g. a
# missing-dylib crash, a code-signing rejection) is a real failure.
set +e
smoke_output=$("$universal_bin" 2>&1)
smoke_status=$?
set -e
if [ "$smoke_status" -ne 1 ]; then
  printf '%s\n' "$smoke_output" >&2
  fail "face-detector exited with unexpected status ${smoke_status} (expected 1 for the no-argument usage error)"
fi
case "$smoke_output" in
  *error*) ;;
  *) fail "face-detector's no-argument output did not look like the expected usage error: ${smoke_output}" ;;
esac

tmp_dest="${DEST}.tmp.$$"
cp "$universal_bin" "$tmp_dest"
chmod +x "$tmp_dest"
mv "$tmp_dest" "$DEST"

[ -x "$DEST" ] || fail "face-detector was installed but is not executable at ${DEST}"

size=$(du -h "$DEST" 2>/dev/null | cut -f1)
log "Installed face-detector -> ${DEST} (${size:-unknown size})"
log "Done."
