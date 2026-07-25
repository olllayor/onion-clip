//! Speech-to-text stage: downloads/caches the Whisper ggml model, converts the
//! input media to 16kHz mono WAV with ffmpeg, and runs whisper.cpp to produce
//! word-level timings.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{command, AppHandle, State};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::events::{self, Stage};
use crate::jobs::{self, Job, JobGuard, JobRegistry};
use crate::path_resolver;

const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";
const MODEL_FILENAME: &str = "ggml-base.en.bin";

/// Every ggml model file (whisper.cpp's own format) starts with this 4-byte
/// magic. This is the strongest thing we can actually assert about a
/// downloaded file without a known-good checksum to pin against, but it is
/// enough to catch truncated/corrupt downloads and stop them being accepted
/// forever.
const GGML_MAGIC: [u8; 4] = *b"ggml";

const MODEL_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The model is ~141MB; this is a generous total budget, not a per-chunk one.
const MODEL_TOTAL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Bounds the gap between successive reads so a connection that stalls
/// mid-download (rather than failing outright) doesn't hang for the entire
/// total budget above.
const MODEL_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MODEL_DOWNLOAD_MAX_ATTEMPTS: u32 = 3;
const MODEL_DOWNLOAD_RETRY_BASE_DELAY: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WordTiming {
    pub word: String,
    pub start: f32, // seconds
    pub end: f32,   // seconds
    pub probability: f32,
}

/// Process-lifetime cache for the loaded whisper model. Building a
/// `WhisperContext` from disk allocates and parses the full ~150MB model, so
/// redoing that on every `transcribe_audio` call (as the previous
/// implementation did) was wasteful.
///
/// `WhisperContext` wraps an `Arc<WhisperInnerContext>`, and whisper-rs itself
/// declares `unsafe impl Send + Sync for WhisperInnerContext` (see its
/// `whisper_ctx.rs`), so `WhisperContext` is already `Send + Sync` via
/// auto-derive through that `Arc` — no unsafe code is needed on our side to
/// share it across the `spawn_blocking` pool. This is just a `Mutex` guarding
/// a lazily-initialised, reference-counted context.
type CachedWhisperContext = (String, Arc<WhisperContext>);
static WHISPER_CONTEXT_CACHE: OnceLock<Mutex<Option<CachedWhisperContext>>> = OnceLock::new();

fn get_or_load_whisper_context(model_path: &str) -> Result<Arc<WhisperContext>, String> {
    let cell = WHISPER_CONTEXT_CACHE.get_or_init(|| Mutex::new(None));
    let mut cached = cell
        .lock()
        .map_err(|_| "Whisper model cache lock was poisoned.".to_string())?;

    if let Some((cached_path, ctx)) = cached.as_ref() {
        if cached_path == model_path {
            return Ok(ctx.clone());
        }
    }

    let ctx = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
        .map_err(|e| format!("Failed to load speech model: {e}"))?;
    let ctx = Arc::new(ctx);
    *cached = Some((model_path.to_string(), ctx.clone()));
    Ok(ctx)
}

/// Deletes the wrapped path on drop, regardless of whether the enclosing
/// scope exited normally, via an early `?`, or via a panic unwind. This is
/// what guarantees the multi-hundred-MB scratch WAV never survives a failed
/// transcription — the previous cleanup call was a plain statement that a
/// `?` earlier in the same block could (and did) skip entirely.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn part_path_for(model_path: &Path) -> PathBuf {
    let mut name = model_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(MODEL_FILENAME)
        .to_string();
    name.push_str(".part");
    model_path.with_file_name(name)
}

/// Check the first 4 bytes of `path` against the ggml magic. Returns `Err` if
/// the file is missing, unreadable, too short, or simply not a ggml file.
fn verify_ggml_magic(path: &Path) -> Result<(), String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Failed to open model file for verification: {e}"))?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .map_err(|e| format!("Model file is too short to be valid: {e}"))?;
    if magic != GGML_MAGIC {
        return Err("Downloaded file is not a valid ggml model (magic bytes mismatch).".to_string());
    }
    Ok(())
}

fn build_model_http_client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(MODEL_CONNECT_TIMEOUT)
        .timeout(MODEL_TOTAL_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// Stream the model body to `part_path`, reporting progress as it goes.
/// Returns the `Content-Length` the server reported, if any, so the caller can
/// cross-check it against bytes actually written. Bounded-memory by
/// construction: each `resp.chunk()` call yields the next buffer off the wire
/// rather than buffering the whole ~141MB body in RAM.
///
/// (Note: reqwest's `bytes_stream()`/`StreamExt` combinator requires the
/// crate's `stream` feature, which is not enabled in `Cargo.toml` — that file
/// is owned by the orchestrator and out of scope here. `Response::chunk()` is
/// part of the base API and gives the same bounded-memory streaming without
/// needing that feature.)
async fn stream_download_once(
    app: &AppHandle,
    client: &Client,
    job: &Job,
    part_path: &Path,
) -> Result<Option<u64>, String> {
    job.check()?;

    let mut resp = client
        .get(MODEL_URL)
        .send()
        .await
        .map_err(|e| format!("Model download request failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Failed to download model: status {}", resp.status()));
    }

    let content_length = resp.content_length();

    let mut file = tokio::fs::File::create(part_path)
        .await
        .map_err(|e| format!("Failed to create temporary model file: {e}"))?;

    let mut downloaded: u64 = 0;
    let mut last_emit = tokio::time::Instant::now();

    loop {
        job.check()?;

        let chunk = tokio::time::timeout(MODEL_CHUNK_IDLE_TIMEOUT, resp.chunk())
            .await
            .map_err(|_| "Model download stalled: no data received in time.".to_string())?
            .map_err(|e| format!("Error while reading model download: {e}"))?;

        let Some(bytes) = chunk else {
            break;
        };

        file.write_all(&bytes)
            .await
            .map_err(|e| format!("Failed to write model data to disk: {e}"))?;
        downloaded += bytes.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(300) {
            let percent = content_length.and_then(|len| {
                if len == 0 {
                    None
                } else {
                    Some((downloaded as f32 / len as f32) * 100.0)
                }
            });
            events::emit(
                app,
                job.id(),
                Stage::Model,
                format!("Downloading speech model… {}MB", downloaded / (1024 * 1024)),
                percent,
            );
            last_emit = tokio::time::Instant::now();
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("Failed to flush model file: {e}"))?;
    drop(file);

    if let Some(expected) = content_length {
        if downloaded != expected {
            return Err(format!(
                "Model download incomplete: expected {expected} bytes, got {downloaded}."
            ));
        }
    }

    Ok(content_length)
}

/// Download the model to `model_path` via a `.part` staging file, with a
/// small bounded retry (exponential backoff) for transient failures, then
/// verify + atomically rename into place. Never leaves a file at `model_path`
/// that hasn't passed the magic-byte check.
async fn download_model(app: &AppHandle, job: &Job, model_path: &Path) -> Result<(), String> {
    let part_path = part_path_for(model_path);
    let client = build_model_http_client()?;

    let mut last_err = String::new();

    for attempt in 1..=MODEL_DOWNLOAD_MAX_ATTEMPTS {
        job.check()?;

        match stream_download_once(app, &client, job, &part_path).await {
            Ok(_) => match verify_ggml_magic(&part_path) {
                Ok(()) => {
                    tokio::fs::rename(&part_path, model_path)
                        .await
                        .map_err(|e| format!("Failed to finalize downloaded model: {e}"))?;
                    return Ok(());
                }
                Err(e) => {
                    last_err = e;
                }
            },
            Err(e) if e == jobs::CANCELLED => {
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(e);
            }
            Err(e) => {
                last_err = e;
            }
        }

        if attempt < MODEL_DOWNLOAD_MAX_ATTEMPTS {
            events::emit(
                app,
                job.id(),
                Stage::Model,
                format!("Download attempt {attempt} failed, retrying…"),
                None,
            );
            let backoff = MODEL_DOWNLOAD_RETRY_BASE_DELAY * 2u32.pow(attempt - 1);
            tokio::time::sleep(backoff).await;
        }
    }

    let _ = tokio::fs::remove_file(&part_path).await;
    Err(format!(
        "Failed to download speech model after {MODEL_DOWNLOAD_MAX_ATTEMPTS} attempts: {last_err}"
    ))
}

/// Shared model-preparation logic used by both the standalone
/// `ensure_model_exists` command and `transcribe_audio` (which must not open
/// a second `JobGuard` under the same `job_id` — see below). Removes any
/// stale `.part` file left over from a previous interrupted run, accepts an
/// existing model file only if it passes the magic-byte check, and
/// re-downloads if it's missing or corrupt.
async fn ensure_model_ready(app: &AppHandle, job: &Job) -> Result<PathBuf, String> {
    let models_dir = path_resolver::model_dir(app)?;
    if !models_dir.exists() {
        fs::create_dir_all(&models_dir)
            .map_err(|e| format!("Failed to create models directory: {e}"))?;
    }

    let model_path = models_dir.join(MODEL_FILENAME);
    let part_path = part_path_for(&model_path);

    // A `.part` file can only exist here because a previous download was
    // interrupted (killed app, crash, network loss) before it could be
    // verified and renamed into place. It's never partially useful, so drop
    // it unconditionally rather than letting `exists()` on some future check
    // treat it as good.
    if part_path.exists() {
        let _ = fs::remove_file(&part_path);
    }

    if model_path.exists() {
        if verify_ggml_magic(&model_path).is_ok() {
            events::emit(app, job.id(), Stage::Model, "Speech model ready.", Some(100.0));
            return Ok(model_path);
        }
        // Previously-truncated/corrupt file: the old code accepted this
        // forever because it only checked `exists()`. Delete and fall
        // through to a fresh download instead of failing forever.
        let _ = fs::remove_file(&model_path);
    }

    job.check()?;
    events::emit(app, job.id(), Stage::Model, "Downloading speech model…", Some(0.0));
    download_model(app, job, &model_path).await?;
    events::emit(app, job.id(), Stage::Model, "Speech model downloaded.", Some(100.0));

    Ok(model_path)
}

#[command]
pub async fn ensure_model_exists(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
) -> Result<String, String> {
    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    ensure_model_ready(&app, job).await?;
    Ok("Model ready".to_string())
}

#[derive(Debug, Clone, PartialEq)]
struct RawToken {
    text: String,
    start: f32,
    end: f32,
    probability: f32,
}

fn is_punctuation_only(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_punctuation())
}

/// Merge whisper.cpp's per-*token* output into per-*word* timings.
///
/// whisper.cpp's tokenizer fragments most words across several tokens: a
/// leading-space token marks the start of a new word, sub-word continuation
/// tokens (no leading space) complete it, and punctuation tokens (also no
/// leading space) attach to the word they follow rather than starting a new
/// one. Emitting one `WordTiming` per raw token — what the previous code did
/// — is what made captions look broken despite the struct/UI both promising
/// "word-level timestamps".
fn merge_tokens_to_words(tokens: &[RawToken]) -> Vec<WordTiming> {
    struct WordAcc {
        text: String,
        start: f32,
        end: f32,
        probs: Vec<f32>,
    }

    let mut words: Vec<WordAcc> = Vec::new();

    for tok in tokens {
        let trimmed = tok.text.trim();
        if trimmed.is_empty() || trimmed.starts_with("[_") {
            continue;
        }

        let punct_only = is_punctuation_only(trimmed);
        let starts_new_word = tok.text.starts_with(' ') && !punct_only;
        let piece = tok.text.strip_prefix(' ').unwrap_or(&tok.text);

        if starts_new_word || words.is_empty() {
            words.push(WordAcc {
                text: piece.to_string(),
                start: tok.start,
                end: tok.end,
                probs: vec![tok.probability],
            });
        } else if let Some(last) = words.last_mut() {
            last.text.push_str(piece);
            last.end = tok.end;
            last.probs.push(tok.probability);
        }
    }

    words
        .into_iter()
        .map(|w| {
            let probability = w.probs.iter().sum::<f32>() / w.probs.len() as f32;
            WordTiming {
                word: w.text,
                start: w.start,
                end: w.end,
                probability,
            }
        })
        .collect()
}

/// Runs entirely inside `spawn_blocking`: decodes the WAV, loads (or reuses
/// the cached) whisper model, and runs inference. `job` is owned (not
/// borrowed) so the whisper abort callback — which whisper.cpp checks between
/// internal steps — can close over it with a `'static` lifetime.
fn transcribe_wav_blocking(
    wav_path: &Path,
    model_path_str: &str,
    job: Job,
) -> Result<Vec<WordTiming>, String> {
    let mut reader =
        hound::WavReader::open(wav_path).map_err(|e| format!("Failed to open WAV file: {e}"))?;

    // Propagate decode errors instead of the previous `unwrap_or(0)`, which
    // silently turned a malformed WAV into digital silence and produced an
    // empty transcript with no error at all.
    let samples: Vec<i16> = reader
        .samples::<i16>()
        .collect::<Result<Vec<i16>, _>>()
        .map_err(|e| format!("Audio data is corrupt and could not be decoded: {e}"))?;

    let audio_data: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();

    job.check()?;

    let ctx = get_or_load_whisper_context(model_path_str)?;
    let mut state = ctx
        .create_state()
        .map_err(|e| format!("Failed to create whisper state: {e}"))?;

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 0 });
    params.set_language(Some("en"));
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(true);

    // whisper.cpp polls this between internal steps (per whisper-rs's
    // `set_abort_callback_safe` docs), so a cancelled job stops inference
    // early instead of always running to completion.
    let abort_job = job.clone();
    params.set_abort_callback_safe(move || abort_job.is_cancelled());

    if let Err(e) = state.full(params, &audio_data[..]) {
        if job.is_cancelled() {
            return Err(jobs::CANCELLED.to_string());
        }
        return Err(format!("Whisper inference failed: {e}"));
    }

    job.check()?;

    let num_segments = state.full_n_segments();
    let mut raw_tokens = Vec::new();

    for i in 0..num_segments {
        let segment = state
            .get_segment(i)
            .ok_or_else(|| "Failed to read a transcription segment.".to_string())?;
        let num_tokens = segment.n_tokens();

        for j in 0..num_tokens {
            let token = segment
                .get_token(j)
                .ok_or_else(|| "Failed to read a transcription token.".to_string())?;
            let token_data = token.token_data();
            let text = token.to_str_lossy().unwrap_or_default().to_string();

            if text.trim().is_empty() || text.starts_with("[_") {
                continue;
            }

            raw_tokens.push(RawToken {
                text,
                start: token_data.t0 as f32 / 100.0,
                end: token_data.t1 as f32 / 100.0,
                probability: token_data.p,
            });
        }
    }

    Ok(merge_tokens_to_words(&raw_tokens))
}

#[command]
pub async fn transcribe_audio(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
    file_path: String,
) -> Result<Vec<WordTiming>, String> {
    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    // Reuses `ensure_model_ready` directly rather than calling the
    // `ensure_model_exists` *command* (which would open its own `JobGuard`
    // under the same `job_id` and remove it from the registry the moment that
    // inner guard drops — silently breaking cancellation for the rest of this
    // call).
    let model_path = ensure_model_ready(&app, job).await?;
    let model_path_str = model_path.to_string_lossy().to_string();

    job.check()?;
    events::emit(&app, &job_id, Stage::Transcribe, "Converting audio…", None);

    // A unique path in the system temp dir, never next to the user's media:
    // the previous `input_path.with_extension("16khz.wav")` replaced
    // everything after the *last* dot (so `My.Talk.mp4` became
    // `My.16khz.wav`), collided across inputs like `A.1.mp4`/`A.2.mp4`, and
    // dropped a multi-hundred-MB scratch file into the user's Downloads
    // folder. `job_id` is already unique per invocation, so it doubles as the
    // uniqueness key here.
    let temp_wav = std::env::temp_dir().join(format!("onion-clip-{job_id}.wav"));
    let _cleanup = TempFileGuard(temp_wav.clone());

    let ffmpeg_path = path_resolver::resolve_bin(&app, "ffmpeg")?;
    let mut cmd = Command::new(&ffmpeg_path);
    cmd.arg("-y") // Overwrite
        .arg("-i")
        .arg(&file_path)
        .arg("-ar")
        .arg("16000") // Sample rate
        .arg("-ac")
        .arg("1") // Mono
        .arg("-f")
        .arg("wav")
        .arg(&temp_wav);

    let output = jobs::run_cancellable(job, &mut cmd).await?;
    if !output.status.success() {
        return Err(format!("FFmpeg failed: {}", String::from_utf8_lossy(&output.stderr)));
    }

    job.check()?;
    events::emit(&app, &job_id, Stage::Transcribe, "Transcribing audio…", None);

    let job_for_blocking = job.clone();
    let timings = tokio::task::spawn_blocking(move || {
        transcribe_wav_blocking(&temp_wav, &model_path_str, job_for_blocking)
    })
    .await
    .map_err(|e| format!("Transcription task panicked: {e}"))??;

    events::emit(
        &app,
        &job_id,
        Stage::Transcribe,
        "Transcription complete.",
        Some(100.0),
    );

    Ok(timings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(text: &str, start: f32, end: f32, probability: f32) -> RawToken {
        RawToken {
            text: text.to_string(),
            start,
            end,
            probability,
        }
    }

    #[test]
    fn merge_tokens_handles_empty_input() {
        assert!(merge_tokens_to_words(&[]).is_empty());
    }

    #[test]
    fn merge_tokens_handles_single_token() {
        let words = merge_tokens_to_words(&[tok(" Hello", 0.0, 0.4, 0.95)]);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].word, "Hello");
        assert_eq!(words[0].start, 0.0);
        assert_eq!(words[0].end, 0.4);
    }

    #[test]
    fn merge_tokens_merges_subword_pieces_into_one_word() {
        // Realistic whisper BPE split: "unbelievable" -> " un" + "believ" + "able"
        let tokens = vec![
            tok(" un", 0.0, 0.2, 0.9),
            tok("believ", 0.2, 0.5, 0.85),
            tok("able", 0.5, 0.7, 0.8),
            tok(" moment", 0.7, 1.1, 0.95),
        ];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].word, "unbelievable");
        assert_eq!(words[0].start, 0.0);
        assert_eq!(words[0].end, 0.7);
        assert_eq!(words[1].word, "moment");
        assert_eq!(words[1].start, 0.7);
        assert_eq!(words[1].end, 1.1);
    }

    #[test]
    fn merge_tokens_attaches_punctuation_to_previous_word_not_a_new_one() {
        let tokens = vec![
            tok(" Hello", 0.0, 0.3, 0.9),
            tok(",", 0.3, 0.35, 0.99),
            tok(" world", 0.4, 0.8, 0.9),
            tok("!", 0.8, 0.85, 0.99),
        ];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].word, "Hello,");
        assert_eq!(words[1].word, "world!");
        assert_eq!(words[1].end, 0.85);
    }

    #[test]
    fn merge_tokens_handles_contractions_with_no_leading_space() {
        // "I'm" -> " I" + "'m"
        let tokens = vec![
            tok(" I", 0.0, 0.1, 0.9),
            tok("'m", 0.1, 0.2, 0.9),
            tok(" here", 0.2, 0.5, 0.9),
        ];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].word, "I'm");
        assert_eq!(words[1].word, "here");
    }

    #[test]
    fn merge_tokens_averages_probability_across_constituent_pieces() {
        let tokens = vec![tok(" un", 0.0, 0.1, 1.0), tok("even", 0.1, 0.2, 0.0)];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 1);
        assert!((words[0].probability - 0.5).abs() < 1e-6);
    }

    #[test]
    fn merge_tokens_skips_blank_tokens_without_starting_bogus_words() {
        let tokens = vec![
            tok(" Hi", 0.0, 0.1, 0.9),
            tok("   ", 0.1, 0.15, 0.9),
            tok(" there", 0.2, 0.4, 0.9),
        ];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].word, "Hi");
        assert_eq!(words[1].word, "there");
    }

    #[test]
    fn merge_tokens_skips_special_placeholder_tokens() {
        let tokens = vec![tok("[_BEG_]", 0.0, 0.0, 1.0), tok(" Hi", 0.0, 0.2, 0.9)];
        let words = merge_tokens_to_words(&tokens);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].word, "Hi");
    }

    #[test]
    fn part_path_for_appends_part_suffix_without_touching_the_stem() {
        let model_path = PathBuf::from("/tmp/models/ggml-base.en.bin");
        let part = part_path_for(&model_path);
        assert_eq!(part, PathBuf::from("/tmp/models/ggml-base.en.bin.part"));
    }

    #[test]
    fn verify_ggml_magic_accepts_a_real_magic_header() {
        let dir = std::env::temp_dir().join(format!("onion-clip-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        let path = dir.join("good.bin");
        fs::write(&path, b"ggmlrestofthefilecontent").expect("write test file");

        assert!(verify_ggml_magic(&path).is_ok());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn verify_ggml_magic_rejects_wrong_magic() {
        let dir = std::env::temp_dir().join(format!("onion-clip-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        let path = dir.join("bad.bin");
        fs::write(&path, b"nota-ggml-file-at-all").expect("write test file");

        assert!(verify_ggml_magic(&path).is_err());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn verify_ggml_magic_rejects_truncated_file() {
        let dir = std::env::temp_dir().join(format!("onion-clip-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        let path = dir.join("truncated.bin");
        fs::write(&path, b"gg").expect("write test file");

        assert!(verify_ggml_magic(&path).is_err());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    }
}
