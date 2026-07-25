//! Render stage: burns captions and applies the planned crop, producing the
//! final vertical clip via ffmpeg.
//!
//! The pure geometry this module drives (the crop expression generator,
//! `seconds_to_ass_time`, scaled-dimension agreement) lives in `geometry.rs`
//! so it is unit-testable without spawning ffmpeg.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use tauri::{command, AppHandle, State};

use crate::events::{self, Stage};
use crate::geometry::{self, CropPlan};
use crate::jobs::{self, JobGuard, JobRegistry};
use crate::path_resolver;
use crate::transcription::WordTiming;

#[derive(Serialize, Deserialize, Debug)]
pub struct RenderConfig {
    pub video_path: String,
    pub start_time: f32,
    pub end_time: f32,
    pub words: Vec<WordTiming>,
    /// `None` means "no crop plan was computed" — fall back to a static
    /// centre crop.
    pub crop_plan: Option<CropPlan>,
}

/// Guard that removes the temporary burned-in `.ass` file on every exit path
/// (success, error, or early return), rather than only after the success
/// check. The previous implementation removed the file after the ffmpeg
/// success check, so any earlier `return Err(...)` (including the ffmpeg
/// failure branch itself, and anything after subtitle-file creation) leaked
/// it.
struct TempAssFile {
    path: PathBuf,
}

impl Drop for TempAssFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Generate ASS subtitle file with Karaoke effects.
fn generate_ass_subtitles(words: Vec<WordTiming>, start_offset: f32) -> Result<String, String> {
    let mut ass_content = String::from(
        "[Script Info]\n\
        Title: Onion Clip Captions\n\
        ScriptType: v4.00+\n\
        WrapStyle: 0\n\
        PlayResX: 1080\n\
        PlayResY: 1920\n\n\
        [V4+ Styles]\n\
        Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
        Style: Default,Arial,70,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,-1,0,0,0,100,100,0,0,1,3,0,2,30,30,180,1\n\n\
        [Events]\n\
        Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
    );

    // Group words into phrases (every 3-5 words or by sentence).
    let mut current_phrase = Vec::new();
    let mut phrases = Vec::new();

    for word in words {
        current_phrase.push(word.clone());

        let ends_sentence = word.word.trim_end().ends_with('.')
            || word.word.trim_end().ends_with('?')
            || word.word.trim_end().ends_with('!');

        if ends_sentence || current_phrase.len() >= 5 {
            phrases.push(current_phrase.clone());
            current_phrase.clear();
        }
    }

    if !current_phrase.is_empty() {
        phrases.push(current_phrase);
    }

    for phrase in phrases {
        // `first()`/`last()` used to be unwrapped here on the strength of the
        // "phrase is never pushed empty" invariant above. Making the emptiness
        // check double as the extraction removes the unwrap without relying on
        // the caller to have gotten that invariant right.
        let (Some(first_word), Some(last_word)) = (phrase.first(), phrase.last()) else {
            continue;
        };

        let phrase_start = first_word.start - start_offset;
        let phrase_end = last_word.end - start_offset;

        let start_time = geometry::seconds_to_ass_time(phrase_start);
        let end_time = geometry::seconds_to_ass_time(phrase_end);

        let mut karaoke_text = String::new();
        for (i, word) in phrase.iter().enumerate() {
            let duration_cs = ((word.end - word.start) * 100.0) as u32;

            if i > 0 {
                karaoke_text.push(' ');
            }

            karaoke_text.push_str(&format!("{{\\k{}}}{}", duration_cs, word.word.trim()));
        }

        ass_content.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            start_time, end_time, karaoke_text
        ));
    }

    Ok(ass_content)
}

#[command]
pub async fn render_clip(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
    config: RenderConfig,
) -> Result<String, String> {
    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    events::emit(&app, &job_id, Stage::Render, "Preparing render…", None);
    println!(
        "Rendering clip: {}s - {}s",
        config.start_time, config.end_time
    );

    let duration = config.end_time - config.start_time;

    let ffmpeg_path = path_resolver::resolve_bin(&app, "ffmpeg")?;
    let ffmpeg_str = ffmpeg_path.to_string_lossy().to_string();

    let mut filters_cmd = tokio::process::Command::new(&ffmpeg_str);
    filters_cmd.arg("-filters");
    let filters_output = jobs::run_cancellable(job, &mut filters_cmd).await?;

    let filters_str = String::from_utf8_lossy(&filters_output.stdout);
    let has_ass = filters_str.contains(" ass ");
    let has_subtitles = filters_str.contains(" subtitles ");
    println!("Filter support - ass: {has_ass}, subtitles: {has_subtitles}");

    // Output paths. Use the user's Downloads folder to avoid permission
    // issues and dev watcher loops.
    let output_dir = dirs::download_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("OnionClipExports");
    fs::create_dir_all(&output_dir)
        .map_err(|e| format!("Failed to create output directory: {e}"))?;

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let output_path = output_dir.join(format!("clip_{timestamp}.mp4"));

    events::emit(
        &app,
        &job_id,
        Stage::Render,
        "Generating captions…",
        Some(10.0),
    );

    let ass_content = generate_ass_subtitles(config.words, config.start_time)?;
    let mut burn_subtitles = false;
    let mut sidecar_path = None;
    let mut ass_filter_path = String::new();
    // Holding this in scope (rather than an `Option<PathBuf>` removed by hand
    // after the success check) means the temp file is cleaned up no matter
    // how this function returns from this point on.
    let mut _temp_ass_guard: Option<TempAssFile> = None;

    if has_ass || has_subtitles {
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join(format!("onion_captions_{job_id}_{timestamp}.ass"));
        let mut file =
            fs::File::create(&path).map_err(|e| format!("Failed to create subtitle file: {e}"))?;
        file.write_all(ass_content.as_bytes())
            .map_err(|e| format!("Failed to write subtitle file: {e}"))?;

        ass_filter_path = path
            .to_string_lossy()
            .replace('\\', "/")
            .replace(':', "\\:");

        _temp_ass_guard = Some(TempAssFile { path });
        burn_subtitles = true;
    } else {
        let path = output_dir.join(format!("clip_{timestamp}.ass"));
        let mut file = fs::File::create(&path)
            .map_err(|e| format!("Failed to create sidecar subtitle file: {e}"))?;
        file.write_all(ass_content.as_bytes())
            .map_err(|e| format!("Failed to write sidecar subtitle file: {e}"))?;
        sidecar_path = Some(path);
        println!("Skipping subtitle burning: filter not supported. Saved sidecar file.");
    }

    events::emit(
        &app,
        &job_id,
        Stage::Render,
        "Computing crop geometry…",
        Some(20.0),
    );

    // Agree on explicit scaled dimensions with the cinematographer through
    // `CropPlan` when one exists. When it doesn't (no crop plan computed —
    // static centre crop), probe the source ourselves and compute the exact
    // same dimensions independently via the shared pure function. Either way
    // the scale filter gets explicit `W:H` — never `-2`, which silently
    // produces a scaled width below the 1080 target whenever the source is
    // narrower than 9:16.
    let (scaled_width, scaled_height, crop_filter) = match &config.crop_plan {
        Some(plan) => {
            let filter = geometry::generate_crop_filter(
                &plan.coords,
                config.start_time,
                duration,
                plan.scaled_width,
                plan.scaled_height,
            );
            (plan.scaled_width, plan.scaled_height, filter)
        }
        None => {
            let ffprobe_path = path_resolver::resolve_bin(&app, "ffprobe")?;
            let ffprobe_str = ffprobe_path.to_string_lossy().to_string();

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
                .arg(&config.video_path);
            let probe_output = jobs::run_cancellable(job, &mut probe_cmd).await?;

            let dims = String::from_utf8_lossy(&probe_output.stdout);
            let mut parts = dims.trim().split('x');
            let w: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1920);
            let h: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1080);

            let (sw, sh) = geometry::compute_scaled_dimensions(w, h);
            let filter = geometry::generate_crop_filter(&[], config.start_time, duration, sw, sh);
            (sw, sh, filter)
        }
    };

    let mut vf_chain = format!("scale={scaled_width}:{scaled_height},{crop_filter}");
    if burn_subtitles {
        if has_ass {
            vf_chain.push_str(&format!(",ass=filename='{ass_filter_path}'"));
        } else if has_subtitles {
            vf_chain.push_str(&format!(",subtitles=filename='{ass_filter_path}'"));
        }
    }

    println!("Final VF chain length: {}", vf_chain.len());

    events::emit(&app, &job_id, Stage::Render, "Rendering video…", Some(30.0));

    let mut command = tokio::process::Command::new(&ffmpeg_str);
    command
        .arg("-ss")
        .arg(config.start_time.to_string())
        .arg("-i")
        .arg(&config.video_path)
        .arg("-t")
        .arg(duration.to_string())
        .arg("-vf")
        .arg(&vf_chain)
        .arg("-c:v")
        .arg("h264_videotoolbox")
        .arg("-b:v")
        .arg("8M")
        .arg("-profile:v")
        .arg("high")
        .arg("-level")
        .arg("4.0")
        .arg("-g")
        .arg("60")
        .arg("-c:a")
        .arg("aac")
        .arg("-b:a")
        .arg("192k")
        .arg("-movflags")
        .arg("+faststart")
        .arg("-y")
        .arg(&output_path);

    let output = jobs::run_cancellable(job, &mut command).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("FFmpeg failed: {stderr}"));
    }

    println!("Video saved to: {output_path:?}");
    events::emit(
        &app,
        &job_id,
        Stage::Render,
        "Render complete.",
        Some(100.0),
    );

    let mut message = output_path.to_string_lossy().to_string();
    if let Some(sidecar) = sidecar_path {
        let sidecar_name = sidecar
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| sidecar.to_string_lossy().to_string());
        message.push_str(&format!(
            " (Captions saved to sidecar file: {sidecar_name})"
        ));
    }

    Ok(message)
}
