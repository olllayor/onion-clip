use tauri::command;
use std::path::PathBuf;
use std::fs;
use whisper_rs::{WhisperContext, FullParams, SamplingStrategy};
use serde::{Serialize, Deserialize};
use tokio::io::AsyncWriteExt;
use reqwest::Client;

const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";
const MODEL_FILENAME: &str = "ggml-base.en.bin";
const FFMPEG_PATH: &str = "/opt/homebrew/opt/ffmpeg-full/bin/ffmpeg";

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WordTiming {
    pub word: String,
    pub start: f32, // seconds
    pub end: f32,   // seconds
    pub probability: f32,
}

fn get_models_dir() -> PathBuf {
    let mut path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    path.push("models");
    path
}

#[command]
pub async fn ensure_model_exists() -> Result<String, String> {
    let models_dir = get_models_dir();
    if !models_dir.exists() {
        fs::create_dir_all(&models_dir).map_err(|e| e.to_string())?;
    }

    let model_path = models_dir.join(MODEL_FILENAME);
    if model_path.exists() {
        return Ok("Model already exists".to_string());
    }

    println!("Downloading Whisper model to {:?}", model_path);
    
    // Download model
    let client = Client::new();
    let resp = client.get(MODEL_URL).send().await.map_err(|e| e.to_string())?;
    
    if !resp.status().is_success() {
        return Err(format!("Failed to download model: status {}", resp.status()));
    }

    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    let mut file = tokio::fs::File::create(&model_path).await.map_err(|e| e.to_string())?;
    file.write_all(&bytes).await.map_err(|e| e.to_string())?;

    Ok("Model downloaded successfully".to_string())
}

#[command]
pub async fn transcribe_audio(file_path: String) -> Result<Vec<WordTiming>, String> {
    println!("Transcribing audio: {}", file_path);
    
    // 1. Ensure Model Exists
    ensure_model_exists().await?;
    let model_path = get_models_dir().join(MODEL_FILENAME);

    // 2. Load Whisper Context
    // WhisperContext::new_with_params and creation of state is relatively fast, but let's be safe.
    let model_path_str = model_path.to_string_lossy().to_string();
    
    // 3. Convert Audio to 16kHz WAV 16-bit Mono using FFmpeg
    let input_path = PathBuf::from(&file_path);
    let temp_wav = input_path.with_extension("16khz.wav");

    println!("Converting audio to 16kHz WAV: {:?}", temp_wav);
    
    let output = tokio::process::Command::new(FFMPEG_PATH)
        .arg("-y") // Overwrite
        .arg("-i")
        .arg(&file_path)
        .arg("-ar")
        .arg("16000") // Sample rate
        .arg("-ac")
        .arg("1")     // Mono
        .arg("-f")
        .arg("wav")
        .arg(&temp_wav)
        .output()
        .await
        .map_err(|e| format!("Failed to execute ffmpeg: {}", e))?;

    if !output.status.success() {
        return Err(format!("FFmpeg failed: {}", String::from_utf8_lossy(&output.stderr)));
    }

    // 4. Read Audio Samples and Run Transcription in a blocking task
    // We move the heavy work to a dedicated thread pool to avoid blocking the async executor.
    let timings = tokio::task::spawn_blocking(move || -> Result<Vec<WordTiming>, String> {
        let mut reader = hound::WavReader::open(&temp_wav).map_err(|e| format!("Failed to open WAV: {}", e))?;
        let samples: Vec<i16> = reader.samples::<i16>().map(|s| s.unwrap_or(0)).collect();
        
        let audio_data: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();

        // Cleanup temp file
        let _ = fs::remove_file(temp_wav);

        // Load model inside blocking task
        let ctx = WhisperContext::new_with_params(
            &model_path_str,
            whisper_rs::WhisperContextParameters::default()
        ).map_err(|e| format!("Failed to load model: {}", e))?;

        let mut state = ctx.create_state().map_err(|e| format!("Failed to create state: {}", e))?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 0 });
        params.set_language(Some("en"));
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_token_timestamps(true);

        println!("Starting transcription...");
        state.full(params, &audio_data[..]).map_err(|e| format!("failed to run model: {}", e))?;

        let num_segments = state.full_n_segments();
        let mut t = Vec::new();

        for i in 0..num_segments {
            let segment = state.get_segment(i).ok_or("failed to get segment")?;
            let num_tokens = segment.n_tokens();

            for j in 0..num_tokens {
                let token = segment.get_token(j).ok_or("failed to get token")?;
                let token_data = token.token_data();
                let text = token.to_str_lossy().unwrap_or_default().to_string();

                if !text.trim().is_empty() && !text.starts_with("[_") {
                     t.push(WordTiming {
                        word: text,
                        start: token_data.t0 as f32 / 100.0,
                        end: token_data.t1 as f32 / 100.0,
                        probability: token_data.p,
                    });
                }
            }
        }
        Ok(t)
    }).await.map_err(|e| format!("Blocking task panicked: {}", e))??;

    println!("Transcription complete. {} words found.", timings.len());
    Ok(timings)
}
