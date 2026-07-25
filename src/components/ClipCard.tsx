import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { ClipState } from "../state/pipelineReducer";
import { clampPercent, formatTimestamp } from "../lib/format";
import { useProgress } from "../hooks/useProgress";
import ProgressBar from "./ProgressBar";

interface ClipCardProps {
  index: number;
  clip: ClipState;
  videoReady: boolean;
  onAnalyzeCrop: (index: number) => void;
  onCancelCrop: (index: number) => void;
  onExportVideo: (index: number) => void;
  onCancelRender: (index: number) => void;
}

export default function ClipCard({
  index,
  clip,
  videoReady,
  onAnalyzeCrop,
  onCancelCrop,
  onExportVideo,
  onCancelRender,
}: ClipCardProps) {
  const { suggestion } = clip;
  const cropProgress = useProgress(clip.crop.kind === "running" ? clip.cropJobId : null);
  const renderProgress = useProgress(
    clip.render.kind === "running" ? clip.renderJobId : null,
  );

  const cropRunning = clip.crop.kind === "running";
  const cropReady = clip.crop.kind === "success" && clip.cropPlan !== null;
  const renderRunning = clip.render.kind === "running";
  const renderDone = clip.render.kind === "success" && clip.outputPath !== null;

  async function handleReveal() {
    if (clip.outputPath) {
      await revealItemInDir(clip.outputPath);
    }
  }

  return (
    <div className="clip-card">
      <div className="clip-header">
        <span className="clip-rank">#{index + 1}</span>
        <div className="virality-meter">
          <div
            className="virality-fill"
            style={{ width: `${clampPercent(suggestion.virality_score)}%` }}
          />
          <span className="virality-score">
            {Math.round(clampPercent(suggestion.virality_score))}%
          </span>
        </div>
      </div>
      <div className="clip-time">
        {formatTimestamp(suggestion.start_time)} &rarr;{" "}
        {formatTimestamp(suggestion.end_time)}
        <span className="duration">
          ({Math.max(0, suggestion.end_time - suggestion.start_time).toFixed(0)}s)
        </span>
      </div>
      <p className="clip-reason">{suggestion.reason}</p>
      <div className="clip-tags">
        {suggestion.tags.map((tag) => (
          <span key={tag} className="tag">
            #{tag}
          </span>
        ))}
      </div>

      {cropRunning ? (
        <ProgressBar
          progress={cropProgress}
          fallbackLabel="Analyzing face tracking"
          onCancel={() => onCancelCrop(index)}
        />
      ) : (
        <button
          type="button"
          className="crop-analyze-button"
          onClick={() => onAnalyzeCrop(index)}
          disabled={!videoReady}
        >
          {cropReady ? "✅ Crop Ready" : "🎯 Analyze Crop"}
        </button>
      )}
      {clip.crop.kind === "error" && <p className="inline-error">{clip.crop.message}</p>}
      {clip.crop.kind === "cancelled" && (
        <p className="inline-neutral">Crop analysis cancelled.</p>
      )}

      {cropReady &&
        (renderRunning ? (
          <ProgressBar
            progress={renderProgress}
            fallbackLabel="Rendering video"
            onCancel={() => onCancelRender(index)}
          />
        ) : (
          <button
            type="button"
            className="export-button"
            onClick={() => onExportVideo(index)}
          >
            &#128640; Export Video
          </button>
        ))}
      {clip.render.kind === "error" && (
        <p className="inline-error">{clip.render.message}</p>
      )}
      {clip.render.kind === "cancelled" && (
        <p className="inline-neutral">Render cancelled.</p>
      )}

      {renderDone && clip.outputPath && (
        <div className="export-result">
          <p className="status-message selectable">{clip.outputPath}</p>
          <button type="button" className="secondary-button" onClick={handleReveal}>
            Reveal in Finder
          </button>
        </div>
      )}
    </div>
  );
}
