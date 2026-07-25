//! Binary and directory resolution.
//!
//! Binaries are looked up bundled-first, then on the system. A `.app` launched
//! from Finder inherits a minimal `PATH` that excludes `/opt/homebrew/bin` and
//! `/usr/local/bin`, so those are probed explicitly rather than relying on `PATH`.

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// Directories probed for system-installed tools, in priority order. Covers
/// Homebrew on Apple Silicon and Intel, MacPorts, and the base system.
const SYSTEM_BIN_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/local/bin",
    "/usr/bin",
    "/bin",
];

/// Resolve the bundled resource directory (e.g. `<App>/Contents/Resources`).
pub fn resource_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().resource_dir().ok()
}

/// Resolve the model cache directory under the app data dir.
pub fn model_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|d| d.join("models"))
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Locate a binary by name.
///
/// Search order:
/// 1. `Resources/bin/<name>` — the bundled copy shipped with the `.app`.
/// 2. Well-known system install directories (see [`SYSTEM_BIN_DIRS`]).
/// 3. Each entry of `$PATH`.
///
/// The error message lists every location probed, so a missing dependency is
/// actionable rather than an opaque `No such file or directory`.
pub fn resolve_bin(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let mut probed: Vec<String> = Vec::new();

    if let Some(res) = resource_dir(app) {
        let bundled = res.join("bin").join(name);
        if is_executable(&bundled) {
            return Ok(bundled);
        }
        probed.push(bundled.to_string_lossy().to_string());
    }

    for dir in SYSTEM_BIN_DIRS {
        let candidate = Path::new(dir).join(name);
        if is_executable(&candidate) {
            return Ok(candidate);
        }
        probed.push(candidate.to_string_lossy().to_string());
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Ok(candidate);
            }
        }
        probed.push(format!("$PATH ({})", path_var.to_string_lossy()));
    }

    Err(format!(
        "Required binary `{name}` was not found. Looked in:\n  {}",
        probed.join("\n  ")
    ))
}
