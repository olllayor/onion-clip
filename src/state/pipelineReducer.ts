/**
 * Explicit state machine for the ingestion -> analysis -> per-clip
 * crop/render pipeline.
 *
 * Replaces the old approach of sniffing a human-readable status string for
 * the substring "successfully" to decide whether the pipeline succeeded.
 * Every async operation here has a real, typed status (`AsyncStatus`)
 * instead of that string being the only source of truth.
 *
 * Per-clip state lives as an array of plain objects (`ClipState`) rather
 * than a `Map` rebuilt from a `useState` closure - every update goes through
 * `dispatch`, which always sees the latest state (React guarantees the
 * reducer function runs against current state), so two clips can be
 * analyzed/rendered concurrently without one clobbering the other.
 */
import type { ClipSuggestion, CropPlan, WordTiming } from "../types";

export type AsyncStatus =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "success" }
  | { kind: "error"; message: string }
  | { kind: "cancelled" };

export const idleStatus: AsyncStatus = { kind: "idle" };

export interface ClipState {
  suggestion: ClipSuggestion;
  crop: AsyncStatus;
  cropJobId: string | null;
  cropPlan: CropPlan | null;
  render: AsyncStatus;
  renderJobId: string | null;
  outputPath: string | null;
}

export interface PipelineState {
  url: string;
  ingest: AsyncStatus;
  ingestJobId: string | null;
  videoPath: string | null;
  words: WordTiming[];
  analyze: AsyncStatus;
  analyzeJobId: string | null;
  clips: ClipState[];
}

export const initialPipelineState: PipelineState = {
  url: "",
  ingest: idleStatus,
  ingestJobId: null,
  videoPath: null,
  words: [],
  analyze: idleStatus,
  analyzeJobId: null,
  clips: [],
};

export type PipelineAction =
  | { type: "SET_URL"; url: string }
  | { type: "INGEST_START"; jobId: string }
  | { type: "INGEST_SUCCESS"; videoPath: string; words: WordTiming[] }
  | { type: "INGEST_ERROR"; message: string }
  | { type: "INGEST_CANCELLED" }
  | { type: "ANALYZE_START"; jobId: string }
  | { type: "ANALYZE_SUCCESS"; clips: ClipSuggestion[] }
  | { type: "ANALYZE_ERROR"; message: string }
  | { type: "ANALYZE_CANCELLED" }
  | { type: "CROP_START"; index: number; jobId: string }
  | { type: "CROP_SUCCESS"; index: number; cropPlan: CropPlan }
  | { type: "CROP_ERROR"; index: number; message: string }
  | { type: "CROP_CANCELLED"; index: number }
  | { type: "RENDER_START"; index: number; jobId: string }
  | { type: "RENDER_SUCCESS"; index: number; outputPath: string }
  | { type: "RENDER_ERROR"; index: number; message: string }
  | { type: "RENDER_CANCELLED"; index: number }
  | { type: "RESET" };

function updateClip(
  clips: ClipState[],
  index: number,
  patch: Partial<ClipState>,
): ClipState[] {
  return clips.map((clip, i) => (i === index ? { ...clip, ...patch } : clip));
}

export function pipelineReducer(
  state: PipelineState,
  action: PipelineAction,
): PipelineState {
  switch (action.type) {
    case "SET_URL":
      return { ...state, url: action.url };

    case "INGEST_START":
      return {
        ...state,
        ingest: { kind: "running" },
        ingestJobId: action.jobId,
        videoPath: null,
        words: [],
        analyze: idleStatus,
        analyzeJobId: null,
        clips: [],
      };

    case "INGEST_SUCCESS":
      return {
        ...state,
        ingest: { kind: "success" },
        videoPath: action.videoPath,
        words: action.words,
      };

    case "INGEST_ERROR":
      return { ...state, ingest: { kind: "error", message: action.message } };

    case "INGEST_CANCELLED":
      return { ...state, ingest: { kind: "cancelled" } };

    case "ANALYZE_START":
      return {
        ...state,
        analyze: { kind: "running" },
        analyzeJobId: action.jobId,
        clips: [],
      };

    case "ANALYZE_SUCCESS":
      return {
        ...state,
        analyze: { kind: "success" },
        clips: action.clips.map((suggestion) => ({
          suggestion,
          crop: idleStatus,
          cropJobId: null,
          cropPlan: null,
          render: idleStatus,
          renderJobId: null,
          outputPath: null,
        })),
      };

    case "ANALYZE_ERROR":
      return { ...state, analyze: { kind: "error", message: action.message } };

    case "ANALYZE_CANCELLED":
      return { ...state, analyze: { kind: "cancelled" } };

    case "CROP_START":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          crop: { kind: "running" },
          cropJobId: action.jobId,
          cropPlan: null,
        }),
      };

    case "CROP_SUCCESS":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          crop: { kind: "success" },
          cropPlan: action.cropPlan,
        }),
      };

    case "CROP_ERROR":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          crop: { kind: "error", message: action.message },
        }),
      };

    case "CROP_CANCELLED":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          crop: { kind: "cancelled" },
        }),
      };

    case "RENDER_START":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          render: { kind: "running" },
          renderJobId: action.jobId,
          outputPath: null,
        }),
      };

    case "RENDER_SUCCESS":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          render: { kind: "success" },
          outputPath: action.outputPath,
        }),
      };

    case "RENDER_ERROR":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          render: { kind: "error", message: action.message },
        }),
      };

    case "RENDER_CANCELLED":
      return {
        ...state,
        clips: updateClip(state.clips, action.index, {
          render: { kind: "cancelled" },
        }),
      };

    case "RESET":
      return initialPipelineState;

    default:
      return state;
  }
}
