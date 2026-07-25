#!/bin/sh
# scripts/fetch-binaries.sh
#
# Downloads static macOS ffmpeg/ffprobe builds into src-tauri/binaries/ so they
# can be bundled into the Tauri app. `tauri.conf.json`'s `bundle.resources`
# copies that directory to `Resources/bin/` in the packaged .app, and
# `src-tauri/src/path_resolver.rs` looks there first at runtime (falling back
# to Homebrew/system installs when running from a dev shell).
#
# Source: evermeet.cx's "getrelease" redirector always points at the latest
# signed universal (arm64 + x86_64) build, so no version number needs to be
# hardcoded here. If evermeet.cx is ever unreachable, osxexperts.net publishes
# arm64-only static builds under versioned filenames — download one manually
# from https://www.osxexperts.net/ and place it at src-tauri/binaries/<name>.
#
# Usage:
#   ./scripts/fetch-binaries.sh          # skip binaries that already exist
#   ./scripts/fetch-binaries.sh --force  # re-download even if present
#
# Exits non-zero on any failure. Never leaves a partial/corrupt binary behind:
# all extraction happens in a scratch directory, and installation into
# src-tauri/binaries/ is a single atomic rename of a fully-verified file.

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)
BIN_DIR="${REPO_ROOT}/src-tauri/binaries"
WORK_DIR=$(mktemp -d "${TMPDIR:-/tmp}/onion-clip-binaries.XXXXXX")

FORCE=0
for arg in "$@"; do
  case "$arg" in
    --force)
      FORCE=1
      ;;
    *)
      echo "fetch-binaries.sh: unknown argument: $arg" >&2
      echo "usage: $0 [--force]" >&2
      exit 1
      ;;
  esac
done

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

mkdir -p "$BIN_DIR"

# download_tool <name> <zip-url>
#
# Downloads a zip archive, extracts the single binary named <name> from it,
# sanity-checks it, and only then installs it at $BIN_DIR/<name> via an atomic
# rename. Any failure along the way aborts the whole script (set -e) without
# ever writing a partial file to $BIN_DIR.
download_tool() {
  name=$1
  url=$2
  dest="${BIN_DIR}/${name}"

  if [ -x "$dest" ] && [ "$FORCE" -ne 1 ]; then
    log "${name} already present at ${dest}, skipping (pass --force to re-download)"
    return 0
  fi

  log "Downloading ${name} from ${url}"
  zip_path="${WORK_DIR}/${name}.zip"

  if command -v curl >/dev/null 2>&1; then
    curl --fail --location --silent --show-error --output "$zip_path" "$url" \
      || fail "curl failed to download ${name} from ${url}"
  elif command -v wget >/dev/null 2>&1; then
    wget --quiet --output-document="$zip_path" "$url" \
      || fail "wget failed to download ${name} from ${url}"
  else
    fail "neither curl nor wget is available to download ${name}"
  fi

  [ -s "$zip_path" ] || fail "downloaded archive for ${name} is empty"

  extract_dir="${WORK_DIR}/${name}-extract"
  mkdir -p "$extract_dir"
  unzip -q -o "$zip_path" -d "$extract_dir" \
    || fail "failed to unzip ${name} archive (is 'unzip' installed?)"

  extracted_bin=$(find "$extract_dir" -type f -name "$name" -perm -u+x | head -n 1)
  if [ -z "$extracted_bin" ]; then
    # Some archives ship the binary without the executable bit set.
    extracted_bin=$(find "$extract_dir" -type f -name "$name" | head -n 1)
  fi
  [ -n "$extracted_bin" ] || fail "archive for ${name} did not contain a file named '${name}'"

  chmod +x "$extracted_bin"

  case "$(file -b "$extracted_bin")" in
    Mach-O*) ;;
    *) fail "downloaded ${name} does not look like a Mach-O binary: $(file -b "$extracted_bin")" ;;
  esac

  "$extracted_bin" -version >/dev/null 2>&1 \
    || fail "downloaded ${name} did not run successfully (-version check failed)"

  tmp_dest="${dest}.tmp.$$"
  cp "$extracted_bin" "$tmp_dest"
  chmod +x "$tmp_dest"
  mv "$tmp_dest" "$dest"

  [ -x "$dest" ] || fail "${name} was installed but is not executable at ${dest}"

  size=$(du -h "$dest" 2>/dev/null | cut -f1)
  log "Installed ${name} -> ${dest} (${size:-unknown size})"
}

log "Fetching static macOS binaries into ${BIN_DIR}"

download_tool "ffmpeg"  "https://evermeet.cx/ffmpeg/getrelease/ffmpeg/zip"
download_tool "ffprobe" "https://evermeet.cx/ffmpeg/getrelease/ffprobe/zip"

log "Done."
log "Summary:"
for name in ffmpeg ffprobe; do
  path="${BIN_DIR}/${name}"
  if [ -x "$path" ]; then
    printf '  %-8s installed  %s\n' "$name" "$path"
  else
    printf '  %-8s MISSING\n' "$name"
    fail "expected ${name} to be installed at ${path} but it is missing"
  fi
done
