import { useReducer, useState, type FormEvent } from "react";
import {
  analyzeClips,
  analyzeCrop,
  cancelJob,
  downloadVideo,
  ensureModelExists,
  renderClip,
  transcribeAudio,
} from "../lib/api";
import { CANCELLED, type RenderConfig, type WordTiming } from "../types";
import { errorMessage, isValidVideoUrl } from "../lib/validate";
import { initialPipelineState, pipelineReducer } from "../state/pipelineReducer";
import { useProgress } from "../hooks/useProgress";
import ApiKeyPanel from "./ApiKeyPanel";
import ProgressBar from "./ProgressBar";
import ClipCard from "./ClipCard";

/** Words overlapping the clip's time window, not just words wholly inside it -
 * a word straddling either boundary should still be burned into the captions. */
function wordsOverlapping(words: WordTiming[], start: number, end: number): WordTiming[] {
  return words.filter((w) => w.end > start && w.start < end);
}

export default function UrlInput() {
  const [state, dispatch] = useReducer(pipelineReducer, initialPipelineState);
  const [urlError, setUrlError] = useState<string | null>(null);
  const [hasApiKey, setHasApiKey] = useState(false);

  const ingestProgress = useProgress(
    state.ingest.kind === "running" ? state.ingestJobId : null,
  );
  const analyzeProgress = useProgress(
    state.analyze.kind === "running" ? state.analyzeJobId : null,
  );

  const ingestBusy = state.ingest.kind === "running";
  const ingestDone = state.ingest.kind === "success";

  async function handleIngestion(e: FormEvent) {
    e.preventDefault();
    if (ingestBusy) return;

    if (!isValidVideoUrl(state.url)) {
      setUrlError("Enter a valid http(s) video URL.");
      return;
    }
    setUrlError(null);

    const jobId = crypto.randomUUID();
    dispatch({ type: "INGEST_START", jobId });

    try {
      const filePath = await downloadVideo(jobId, state.url.trim());
      await ensureModelExists(jobId);
      const words = await transcribeAudio(jobId, filePath);
      dispatch({ type: "INGEST_SUCCESS", videoPath: filePath, words });
    } catch (error) {
      if (error === CANCELLED) {
        dispatch({ type: "INGEST_CANCELLED" });
      } else {
        dispatch({ type: "INGEST_ERROR", message: errorMessage(error) });
      }
    }
  }

  function handleCancelIngest() {
    if (state.ingestJobId) {
      void cancelJob(state.ingestJobId);
    }
  }

  async function handleAnalyze() {
    if (!state.words.length || !hasApiKey || state.analyze.kind === "running") {
      return;
    }
    const jobId = crypto.randomUUID();
    dispatch({ type: "ANALYZE_START", jobId });
    try {
      const clips = await analyzeClips(jobId, state.words);
      dispatch({ type: "ANALYZE_SUCCESS", clips });
    } catch (error) {
      if (error === CANCELLED) {
        dispatch({ type: "ANALYZE_CANCELLED" });
      } else {
        dispatch({ type: "ANALYZE_ERROR", message: errorMessage(error) });
      }
    }
  }

  function handleCancelAnalyze() {
    if (state.analyzeJobId) {
      void cancelJob(state.analyzeJobId);
    }
  }

  async function handleAnalyzeCrop(index: number) {
    if (!state.videoPath) return;
    const clip = state.clips[index];
    const jobId = crypto.randomUUID();
    dispatch({ type: "CROP_START", index, jobId });
    try {
      const cropPlan = await analyzeCrop(
        jobId,
        state.videoPath,
        clip.suggestion.start_time,
        clip.suggestion.end_time,
      );
      dispatch({ type: "CROP_SUCCESS", index, cropPlan });
    } catch (error) {
      if (error === CANCELLED) {
        dispatch({ type: "CROP_CANCELLED", index });
      } else {
        dispatch({ type: "CROP_ERROR", index, message: errorMessage(error) });
      }
    }
  }

  function handleCancelCrop(index: number) {
    const jobId = state.clips[index]?.cropJobId;
    if (jobId) void cancelJob(jobId);
  }

  async function handleExportVideo(index: number) {
    if (!state.videoPath) return;
    const clip = state.clips[index];
    if (!clip.cropPlan) return;

    const jobId = crypto.randomUUID();
    dispatch({ type: "RENDER_START", index, jobId });
    try {
      const config: RenderConfig = {
        video_path: state.videoPath,
        start_time: clip.suggestion.start_time,
        end_time: clip.suggestion.end_time,
        words: wordsOverlapping(
          state.words,
          clip.suggestion.start_time,
          clip.suggestion.end_time,
        ),
        crop_plan: clip.cropPlan,
      };
      const outputPath = await renderClip(jobId, config);
      dispatch({ type: "RENDER_SUCCESS", index, outputPath });
    } catch (error) {
      if (error === CANCELLED) {
        dispatch({ type: "RENDER_CANCELLED", index });
      } else {
        dispatch({ type: "RENDER_ERROR", index, message: errorMessage(error) });
      }
    }
  }

  function handleCancelRender(index: number) {
    const jobId = state.clips[index]?.renderJobId;
    if (jobId) void cancelJob(jobId);
  }

  function handleReset() {
    dispatch({ type: "RESET" });
    setUrlError(null);
  }

  return (
    <div className="url-input-container">
      <form onSubmit={handleIngestion} className="ingestion-form">
        <input
          id="youtube-url-input"
          type="url"
          placeholder="Paste YouTube URL here"
          value={state.url}
          onChange={(e) => {
            dispatch({ type: "SET_URL", url: e.target.value });
            if (urlError) setUrlError(null);
          }}
          className="input-field"
          disabled={ingestBusy}
        />
        {!ingestBusy && (
          <button type="submit" disabled={!state.url.trim()} className="primary-button">
            Start Ingestion
          </button>
        )}
      </form>
      {urlError && <p className="inline-error">{urlError}</p>}

      {ingestBusy && (
        <div className="status-area">
          <ProgressBar
            progress={ingestProgress}
            fallbackLabel="Starting..."
            onCancel={handleCancelIngest}
          />
        </div>
      )}

      {state.ingest.kind === "error" && (
        <div className="status-area">
          <p className="inline-error">{state.ingest.message}</p>
          <button onClick={handleReset} className="secondary-button reset-link">
            Start New Link
          </button>
        </div>
      )}

      {state.ingest.kind === "cancelled" && (
        <div className="status-area">
          <p className="inline-neutral">Ingestion cancelled.</p>
          <button onClick={handleReset} className="secondary-button reset-link">
            Start New Link
          </button>
        </div>
      )}

      {ingestDone && (
        <div className="status-area">
          <div className="status-badge">
            <svg
              width="16"
              height="16"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="3"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <polyline points="20 6 9 17 4 12"></polyline>
            </svg>
            Ready for Editing
          </div>

          {state.words.length > 0 && (
            <div className="transcription-preview">
              <h3>Word-level Timestamps:</h3>
              <div className="words-cloud">
                {state.words.slice(0, 50).map((t, i) => (
                  <span
                    key={i}
                    className="word-token"
                    title={`${t.start.toFixed(2)}s - ${t.end.toFixed(2)}s`}
                  >
                    {t.word}
                  </span>
                ))}
                {state.words.length > 50 && <span>...</span>}
              </div>

              <ApiKeyPanel hasKey={hasApiKey} onChange={setHasApiKey} />

              {state.analyze.kind === "running" ? (
                <ProgressBar
                  progress={analyzeProgress}
                  fallbackLabel="Analyzing for viral clips"
                  onCancel={handleCancelAnalyze}
                />
              ) : (
                <div className="analysis-controls">
                  <button
                    onClick={handleAnalyze}
                    disabled={!hasApiKey}
                    className="analyze-button"
                  >
                    &#127916; Find Viral Clips
                  </button>
                </div>
              )}
              {state.analyze.kind === "error" && (
                <p className="inline-error">{state.analyze.message}</p>
              )}
              {state.analyze.kind === "cancelled" && (
                <p className="inline-neutral">Analysis cancelled.</p>
              )}
            </div>
          )}

          {state.clips.length > 0 && (
            <div className="clip-suggestions">
              <h3>&#128293; Viral Clip Suggestions</h3>
              <div className="clips-grid">
                {state.clips.map((clip, i) => (
                  <ClipCard
                    key={i}
                    index={i}
                    clip={clip}
                    videoReady={Boolean(state.videoPath)}
                    onAnalyzeCrop={handleAnalyzeCrop}
                    onCancelCrop={handleCancelCrop}
                    onExportVideo={handleExportVideo}
                    onCancelRender={handleCancelRender}
                  />
                ))}
              </div>
            </div>
          )}

          <button onClick={handleReset} className="secondary-button reset-link">
            Start New Link
          </button>
        </div>
      )}
    </div>
  );
}
