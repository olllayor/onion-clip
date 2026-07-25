//! Video download stage: fetches a URL with `yt-dlp` into the user's Downloads
//! folder, merged to mp4 via the resolved `ffmpeg` binary.
//!
//! Security note: the input URL is untrusted (it comes straight from the
//! webview). Before this module's fix, the raw string was appended as yt-dlp's
//! final argument with no `--` separator, so a string like `--exec=touch /tmp/x`
//! was parsed as a yt-dlp *option* rather than a URL, giving arbitrary command
//! execution. `validate_download_url` now rejects anything that is not an
//! absolute `http`/`https` URL, and the command additionally inserts a literal
//! `--` before the URL argument so yt-dlp stops option parsing regardless.

use std::path::PathBuf;

use tauri::{command, AppHandle, State};
use tokio::process::Command;
use url::Url;

use crate::events::{self, Stage};
use crate::jobs::{self, JobGuard, JobRegistry};
use crate::path_resolver;

/// Validate that `input` is safe to hand to `yt-dlp` as the URL argument.
///
/// Only absolute `http`/`https` URLs with a non-empty host are accepted. This
/// rejects:
/// - option-injection strings (`--exec=...`) — they have no URL scheme, so
///   `Url::parse` fails outright;
/// - `file://` and other local-access schemes;
/// - `javascript:` and similar pseudo-schemes;
/// - empty input;
/// - bare hostnames with no scheme (`Url::parse` treats these as relative and
///   rejects them).
fn validate_download_url(input: &str) -> Result<Url, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Please enter a video URL.".to_string());
    }

    let parsed =
        Url::parse(trimmed).map_err(|e| format!("\"{trimmed}\" is not a valid URL ({e}))."))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Unsupported URL scheme \"{other}\". Only http:// and https:// links are allowed."
            ));
        }
    }

    match parsed.host_str() {
        Some(host) if !host.is_empty() => {}
        _ => return Err("URL must include a host name.".to_string()),
    }

    Ok(parsed)
}

/// Best-effort extraction of the highest `[download]  NN.N% of ...` percentage
/// found anywhere in `output`. Returns `None` if no such line is present (e.g.
/// yt-dlp printed nothing but its final `--print` line, which happens for very
/// short downloads or cached files).
fn parse_download_percent(output: &str) -> Option<f32> {
    output
        .lines()
        .filter_map(|line| {
            let idx = line.find("[download]")?;
            let rest = line[idx + "[download]".len()..].trim_start();
            let percent_str = rest.split('%').next()?;
            percent_str.trim().parse::<f32>().ok()
        })
        .fold(None, |max, cur| match max {
            Some(m) if m >= cur => Some(m),
            _ => Some(cur),
        })
}

/// Take the last non-empty line of `stdout` as the reported output path, and
/// verify it actually exists on disk. yt-dlp's `--print after_move:filepath`
/// line can be preceded by progress/warning lines, so blindly trusting the
/// whole trimmed stdout (the previous behaviour) could return garbage.
fn extract_output_path(stdout: &str) -> Result<PathBuf, String> {
    let last_line = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .next_back()
        .ok_or_else(|| "yt-dlp did not report an output file path.".to_string())?;

    let path = PathBuf::from(last_line);
    if !path.exists() {
        return Err(format!(
            "yt-dlp reported output file \"{last_line}\" but it does not exist on disk."
        ));
    }

    Ok(path)
}

#[command]
pub async fn download_video(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
    url: String,
) -> Result<String, String> {
    let parsed_url = validate_download_url(&url)?;

    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    events::emit(&app, &job_id, Stage::Download, "Preparing download…", None);

    // Bundled-first binary resolution: a Finder-launched .app inherits a
    // minimal PATH that excludes /opt/homebrew/bin, so `Command::new("yt-dlp")`
    // silently fails there even though it works from a dev shell.
    let yt_dlp_path = path_resolver::resolve_bin(&app, "yt-dlp")?;
    let ffmpeg_path = path_resolver::resolve_bin(&app, "ffmpeg")?;

    // Use the user's real Downloads folder so the bundled app has write access.
    let output_dir = dirs::download_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("OnionClipDownloads");
    std::fs::create_dir_all(&output_dir)
        .map_err(|e| format!("Failed to create download directory: {e}"))?;

    // Configure the filename template to avoid conflicts. PathBuf is passed
    // directly to `.arg()` below (it implements AsRef<OsStr>) so this never
    // panics on a non-UTF-8 home directory.
    let output_template = output_dir.join("%(title)s.%(ext)s");

    let mut cmd = Command::new(&yt_dlp_path);
    cmd.arg("--ffmpeg-location")
        .arg(&ffmpeg_path)
        .arg("-f")
        .arg("bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/best") // Prefer mp4
        .arg("--merge-output-format")
        .arg("mp4") // Force merge to mp4
        .arg("--newline") // one progress line per update, not \r-overwritten
        .arg("--print")
        .arg("after_move:filepath") // Print the final filepath
        .arg("-o")
        .arg(&output_template)
        // Everything after `--` is treated as a positional argument, never an
        // option, regardless of what the URL string starts with.
        .arg("--")
        .arg(parsed_url.as_str());

    events::emit(&app, &job_id, Stage::Download, "Downloading video…", None);

    let output = jobs::run_cancellable(job, &mut cmd).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("yt-dlp failed: {stderr}"));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);

    // `run_cancellable` only returns once the process has exited, so this is
    // necessarily a post-hoc summary rather than a live progress stream: the
    // shared job contract (jobs.rs, owned elsewhere) reports output as a single
    // batch, not incrementally. Surface the highest percentage we saw so the
    // final event is more informative than a bare "done", but do not pretend
    // this arrived while the download was in flight.
    if let Some(pct) = parse_download_percent(&stdout) {
        events::emit(
            &app,
            &job_id,
            Stage::Download,
            format!("Downloaded {pct:.1}%"),
            Some(pct),
        );
    }

    let path = extract_output_path(&stdout)?;
    let path_string = path.to_string_lossy().to_string();

    events::emit(
        &app,
        &job_id,
        Stage::Download,
        "Download complete.",
        Some(100.0),
    );

    Ok(path_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_download_url_accepts_https() {
        let result = validate_download_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(result.is_ok(), "expected valid https URL to be accepted");
    }

    #[test]
    fn validate_download_url_accepts_http() {
        let result = validate_download_url("http://example.com/video");
        assert!(result.is_ok(), "expected valid http URL to be accepted");
    }

    #[test]
    fn validate_download_url_rejects_argument_injection() {
        let result = validate_download_url("--exec=touch /tmp/x");
        assert!(
            result.is_err(),
            "expected option-injection string to be rejected"
        );
    }

    #[test]
    fn validate_download_url_rejects_file_scheme() {
        let result = validate_download_url("file:///etc/passwd");
        assert!(result.is_err(), "expected file:// URL to be rejected");
    }

    #[test]
    fn validate_download_url_rejects_javascript_scheme() {
        let result = validate_download_url("javascript:alert(1)");
        assert!(result.is_err(), "expected javascript: URL to be rejected");
    }

    #[test]
    fn validate_download_url_rejects_empty_string() {
        let result = validate_download_url("");
        assert!(result.is_err(), "expected empty string to be rejected");
    }

    #[test]
    fn validate_download_url_rejects_bare_hostname() {
        let result = validate_download_url("example.com");
        assert!(
            result.is_err(),
            "expected a bare hostname with no scheme to be rejected"
        );
    }

    #[test]
    fn parse_download_percent_finds_highest_value() {
        let output = "\
[download]   0.0% of 10.00MiB at Unknown speed
[download]  42.3% of 10.00MiB at  1.20MiB/s ETA 00:05
[download]  99.9% of 10.00MiB at  1.50MiB/s ETA 00:00
";
        assert_eq!(parse_download_percent(output), Some(99.9));
    }

    #[test]
    fn parse_download_percent_returns_none_when_absent() {
        let output = "/Users/me/Downloads/OnionClipDownloads/My Video.mp4\n";
        assert_eq!(parse_download_percent(output), None);
    }

    #[test]
    fn extract_output_path_rejects_nonexistent_path() {
        let stdout = "/this/path/definitely/does/not/exist/on/disk.mp4\n";
        let result = extract_output_path(stdout);
        assert!(result.is_err(), "expected nonexistent path to be rejected");
    }

    #[test]
    fn extract_output_path_takes_last_non_empty_line() {
        // Simulate a progress line followed by the real --print output line.
        let existing = std::env::temp_dir();
        let stdout = format!(
            "[download]  50.0% of 10.00MiB\n{}\n",
            existing.to_string_lossy()
        );
        let result = extract_output_path(&stdout).expect("temp dir should exist");
        assert_eq!(result, existing);
    }
}
