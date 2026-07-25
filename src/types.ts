/**
 * TypeScript mirrors of the Rust structs exposed across the Tauri IPC boundary.
 *
 * Tauri converts camelCase JS *argument names* to snake_case Rust *parameter
 * names* automatically (e.g. `invoke("transcribe_audio", { filePath })` binds
 * to `fn transcribe_audio(file_path: String)`). That conversion does NOT apply
 * to the fields *inside* a JSON object payload - those are serde-(de)serialized
 * verbatim, so any struct sent as a single `config` object must keep its
 * Rust field names (snake_case) exactly as-is. All the `*Config`/`*Plan`
 * shapes below are payload objects, so they stay snake_case.
 */

/** Mirrors `transcription::WordTiming`. */
export interface WordTiming {
  word: string;
  start: number;
  end: number;
  probability: number;
}

/** Mirrors `analysis::ClipSuggestion`. */
export interface ClipSuggestion {
  start_time: number;
  end_time: number;
  virality_score: number;
  reason: string;
  tags: string[];
}

/** Mirrors `geometry::CropCoordinate`. */
export interface CropCoordinate {
  timestamp: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Mirrors `geometry::CropPlan`. */
export interface CropPlan {
  scaled_width: number;
  scaled_height: number;
  coords: CropCoordinate[];
}

/** Mirrors `renderer::RenderConfig`. Sent as the `config` object argument. */
export interface RenderConfig {
  video_path: string;
  start_time: number;
  end_time: number;
  words: WordTiming[];
  crop_plan: CropPlan | null;
}

/** Mirrors `events::Stage` (serde `rename_all = "lowercase"`). */
export type Stage = "download" | "model" | "transcribe" | "analyze" | "crop" | "render";

/** Mirrors `events::Progress`. */
export interface Progress {
  job_id: string;
  stage: Stage;
  message: string;
  percent: number | null;
}

/** Sentinel error string emitted by the Rust side when a job is cancelled. */
export const CANCELLED = "__onion_cancelled__";

/** Event name the Rust side emits progress updates on (mirrors `events::PROGRESS_EVENT`). */
export const PROGRESS_EVENT = "onion://progress";

/** Human-readable labels for each pipeline stage, used in the progress UI. */
export const STAGE_LABELS: Record<Stage, string> = {
  download: "Downloading video",
  model: "Preparing transcription model",
  transcribe: "Transcribing audio",
  analyze: "Analyzing for viral clips",
  crop: "Analyzing face tracking",
  render: "Rendering video",
};
