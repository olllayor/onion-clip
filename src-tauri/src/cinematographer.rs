//! Crop-planning stage: extracts sampled frames from the selected clip, runs
//! face detection on each one (via a bundled Swift/Vision helper binary), and
//! turns the detections into a [`CropPlan`] the renderer can execute exactly.
//!
//! The pure geometry (smoothing, scaling, coordinate generation) lives in
//! `geometry.rs` so it can be unit tested without spawning any subprocess.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{command, AppHandle, State};
use tokio::sync::Semaphore;

use crate::events::{self, Stage};
use crate::geometry::{self, CropPlan, FaceDetection};
use crate::jobs::{self, Job, JobGuard, JobRegistry};
use crate::path_resolver;

#[derive(Serialize, Deserialize)]
struct SwiftFaceResult {
    faces: Vec<SwiftFace>,
}

#[derive(Serialize, Deserialize)]
struct SwiftFace {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    confidence: f64,
}

/// A unique-per-invocation scratch directory for extracted frame PNGs, removed
/// on every exit path (success, error, or panic-unwind) via `Drop`.
///
/// The previous implementation used a single fixed path
/// (`/tmp/onion_frames`), so two concurrent `analyze_crop` calls would
/// `remove_dir_all` each other's in-flight frames, and extracted PNGs were
/// never cleaned up at all.
struct TempFrameDir {
    path: PathBuf,
}

impl TempFrameDir {
    fn new(job_id: &str) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("onion_frames_{job_id}_{nanos}"));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed to create temp frame directory: {e}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempFrameDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Extract frames from `video_path` at a constant 5fps into `frame_dir`.
///
/// Frame timestamps are derived directly from the forced `fps=5` filter
/// rather than probed via `ffprobe`: frame `i` (0-indexed) lands
/// deterministically at `start_time + i / 5.0`. The previous implementation
/// asked `ffprobe` for `frame=pkt_pts_time`, a field FFmpeg renamed to
/// `pts_time` in v5 and removed entirely in v7; on this machine's FFmpeg 8.1
/// it returned nothing, so `pts_list` was always empty and the code silently
/// took a `0.2s`-per-frame fallback — the same math this function now uses
/// directly, minus the pointless subprocess. (It was also wrong on FFmpeg
/// versions where the probe *did* return data: it paired frames extracted at
/// a forced 5fps against source-rate PTS values, which do not correspond to
/// the same frames.)
async fn extract_frames(
    job: &Job,
    ffmpeg: &str,
    video_path: &str,
    start_time: f32,
    end_time: f32,
    frame_dir: &Path,
) -> Result<Vec<(f32, String)>, String> {
    let duration = end_time - start_time;
    let output_pattern = frame_dir.join("frame_%04d.png");

    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.arg("-ss")
        .arg(start_time.to_string())
        .arg("-i")
        .arg(video_path)
        .arg("-t")
        .arg(duration.to_string())
        .arg("-vf")
        .arg("fps=5") // 5 frames per second for smoother tracking
        .arg("-q:v")
        .arg("2") // high quality
        .arg(&output_pattern);

    let output = jobs::run_cancellable(job, &mut cmd).await?;
    if !output.status.success() {
        return Err(format!(
            "FFmpeg failed extracting frames: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let mut entries: Vec<_> = fs::read_dir(frame_dir)
        .map_err(|e| format!("Failed to read frame directory: {e}"))?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.path());

    let mut frames = Vec::new();
    let mut idx: usize = 0;
    for entry in &entries {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("png") {
            let path_str = path
                .to_str()
                .ok_or_else(|| format!("Frame path is not valid UTF-8: {path:?}"))?
                .to_string();
            let timestamp = start_time + (idx as f32) / 5.0;
            frames.push((timestamp, path_str));
            idx += 1;
        }
    }

    Ok(frames)
}

/// Run the face-detector helper binary on a single frame.
///
/// A JSON parse failure on one frame used to abort the entire analysis via a
/// bare `?`; it is now treated the same as "no face found in this frame" —
/// logged and skipped, not fatal.
async fn detect_face_in_frame(
    job: &Job,
    frame_path: &str,
    swift_binary: &str,
) -> Result<Option<SwiftFace>, String> {
    let mut cmd = tokio::process::Command::new(swift_binary);
    cmd.arg(frame_path);

    let output = jobs::run_cancellable(job, &mut cmd).await?;

    if !output.status.success() {
        eprintln!("Face detector failed for frame: {frame_path}");
        return Ok(None);
    }

    let json_str = String::from_utf8_lossy(&output.stdout);
    let mut result: SwiftFaceResult = match serde_json::from_str(&json_str) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to parse face detection JSON for {frame_path}: {e}");
            return Ok(None);
        }
    };

    // Largest face by area — the comment here used to claim the first face
    // returned was "the largest" but nothing sorted for it.
    result.faces.sort_by(|a, b| {
        let area_a = a.width * a.height;
        let area_b = b.width * b.height;
        area_b
            .partial_cmp(&area_a)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(result.faces.into_iter().next())
}

/// Run face detection over every extracted frame concurrently, bounded to a
/// small worker pool so this does not spawn hundreds of subprocesses at once.
///
/// The previous implementation used `std::process::Command` synchronously in
/// a plain `for` loop — once per frame, blocking the async runtime for the
/// full duration of every detection (300 blocking spawns for a 60s clip).
/// Frame order is preserved in the returned `Vec` regardless of which
/// detection finishes first: each task is spawned up front (in frame order)
/// and the handles are awaited back in that same order.
async fn detect_faces_concurrent(
    app: &AppHandle,
    job: &Job,
    job_id: &str,
    frames: Vec<(f32, String)>,
    swift_binary: &str,
) -> Result<Vec<FaceDetection>, String> {
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8);
    let semaphore = Arc::new(Semaphore::new(worker_count));
    let total = frames.len();

    let mut handles = Vec::with_capacity(total);
    for (timestamp, frame_path) in frames {
        let sem = semaphore.clone();
        let job = job.clone();
        let swift = swift_binary.to_string();
        handles.push(tokio::spawn(async move {
            let _permit = sem
                .acquire_owned()
                .await
                .map_err(|e| format!("Semaphore closed unexpectedly: {e}"))?;
            let face = detect_face_in_frame(&job, &frame_path, &swift).await?;
            Ok::<(f32, Option<SwiftFace>), String>((timestamp, face))
        }));
    }

    let mut detections = Vec::with_capacity(total);
    for (i, handle) in handles.into_iter().enumerate() {
        let (timestamp, face) = handle
            .await
            .map_err(|e| format!("Face detection task failed to join: {e}"))??;

        if let Some(face) = face {
            detections.push(FaceDetection {
                timestamp,
                x: face.x as f32,
                y: face.y as f32,
                width: face.width as f32,
                height: face.height as f32,
                confidence: face.confidence as f32,
            });
        }

        let done = i + 1;
        events::emit(
            app,
            job_id,
            Stage::Crop,
            format!("Detecting faces: frame {done}/{total}"),
            Some((done as f32 / total.max(1) as f32) * 90.0),
        );
        job.check()?;
    }

    Ok(detections)
}

#[command]
pub async fn analyze_crop(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
    video_path: String,
    start_time: f32,
    end_time: f32,
) -> Result<CropPlan, String> {
    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    events::emit(&app, &job_id, Stage::Crop, "Preparing crop analysis…", None);

    let ffmpeg = path_resolver::resolve_bin(&app, "ffmpeg")?;
    let ffprobe = path_resolver::resolve_bin(&app, "ffprobe")?;
    let swift_binary = path_resolver::resolve_bin(&app, "face-detector")?;

    let ffmpeg_str = ffmpeg.to_string_lossy().to_string();
    let ffprobe_str = ffprobe.to_string_lossy().to_string();
    let swift_str = swift_binary.to_string_lossy().to_string();

    // Unique per-invocation temp dir, cleaned up on every exit path via Drop.
    let frame_dir = TempFrameDir::new(&job_id)?;

    events::emit(&app, &job_id, Stage::Crop, "Extracting frames…", None);
    let frames = extract_frames(
        job,
        &ffmpeg_str,
        &video_path,
        start_time,
        end_time,
        &frame_dir.path,
    )
    .await?;

    if frames.is_empty() {
        return Err("No frames could be extracted from the selected clip.".to_string());
    }
    let total_frames = frames.len();

    events::emit(
        &app,
        &job_id,
        Stage::Crop,
        format!("Detecting faces in {total_frames} frames…"),
        Some(0.0),
    );
    let detections = detect_faces_concurrent(&app, job, &job_id, frames, &swift_str).await?;

    println!(
        "Detected faces in {} out of {} frames ({}% coverage)",
        detections.len(),
        total_frames,
        (detections.len() as f32 / total_frames as f32 * 100.0) as i32
    );

    if detections.is_empty() {
        return Err(
            "No faces detected in video segment. Try a different clip or ensure face is visible."
                .to_string(),
        );
    }

    events::emit(
        &app,
        &job_id,
        Stage::Crop,
        "Smoothing crop path…",
        Some(92.0),
    );
    let smoothed = geometry::smooth_coordinates(detections, 0.1);

    // Probe the source's real dimensions, then agree on explicit scaled
    // dimensions with the renderer through `CropPlan` — never an ffmpeg `-2`
    // guess computed independently on each side.
    let mut probe_cmd = tokio::process::Command::new(&ffprobe_str);
    probe_cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=s=x:p=0",
        ])
        .arg(&video_path);
    let probe_output = jobs::run_cancellable(job, &mut probe_cmd).await?;

    let dimensions = String::from_utf8_lossy(&probe_output.stdout);
    let mut parts = dimensions.trim().split('x');
    let video_width: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1920);
    let video_height: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1080);

    let (scaled_width, scaled_height) =
        geometry::compute_scaled_dimensions(video_width, video_height);

    println!(
        "Video {video_width}x{video_height} -> scaled {scaled_width}x{scaled_height} for crop calculation"
    );

    let coords = geometry::generate_crop_coords(smoothed, scaled_width, scaled_height);

    events::emit(
        &app,
        &job_id,
        Stage::Crop,
        "Crop analysis complete.",
        Some(100.0),
    );

    Ok(CropPlan {
        scaled_width,
        scaled_height,
        coords,
    })
}
