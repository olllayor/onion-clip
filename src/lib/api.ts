/**
 * Typed wrappers around every Tauri command. This is the ONLY module that is
 * allowed to call `invoke` directly - everything else in the app goes through
 * these functions, so the IPC boundary has exactly one place to fix if a Rust
 * signature changes.
 *
 * Argument names passed to `invoke` are camelCase (Tauri converts them to the
 * snake_case Rust parameter names for us); the *fields* of any object payload
 * (e.g. `RenderConfig`) are serde-deserialized as-is and must stay snake_case
 * to match the Rust struct definitions in `src-tauri/src/*.rs`.
 */
import { invoke } from "@tauri-apps/api/core";
import type { ClipSuggestion, CropPlan, RenderConfig, WordTiming } from "../types";

export function downloadVideo(jobId: string, url: string): Promise<string> {
  return invoke<string>("download_video", { jobId, url });
}

export function ensureModelExists(jobId: string): Promise<string> {
  return invoke<string>("ensure_model_exists", { jobId });
}

export function transcribeAudio(jobId: string, filePath: string): Promise<WordTiming[]> {
  return invoke<WordTiming[]>("transcribe_audio", { jobId, filePath });
}

export function analyzeClips(
  jobId: string,
  words: WordTiming[],
): Promise<ClipSuggestion[]> {
  return invoke<ClipSuggestion[]>("analyze_clips", { jobId, words });
}

export function analyzeCrop(
  jobId: string,
  videoPath: string,
  startTime: number,
  endTime: number,
): Promise<CropPlan> {
  return invoke<CropPlan>("analyze_crop", {
    jobId,
    videoPath,
    startTime,
    endTime,
  });
}

export function renderClip(jobId: string, config: RenderConfig): Promise<string> {
  return invoke<string>("render_clip", { jobId, config });
}

export function cancelJob(jobId: string): Promise<void> {
  return invoke<void>("cancel_job", { jobId });
}

export function saveApiKey(key: string): Promise<void> {
  return invoke<void>("save_api_key", { key });
}

/** Returns whether a key is currently stored - the secret itself is never returned. */
export function loadApiKey(): Promise<boolean> {
  return invoke<boolean>("load_api_key");
}

export function deleteApiKey(): Promise<void> {
  return invoke<void>("delete_api_key");
}
