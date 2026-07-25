import type { Progress } from "../types";
import { STAGE_LABELS } from "../types";

interface ProgressBarProps {
  progress: Progress | null;
  /** Fallback label shown before the first progress event arrives. */
  fallbackLabel: string;
  onCancel: () => void;
  cancelling?: boolean;
}

/**
 * A determinate bar when `progress.percent` is a number, an indeterminate
 * (animated, unknown-width) bar otherwise - plus the current stage label and
 * a Cancel button for the in-flight operation.
 */
export default function ProgressBar({
  progress,
  fallbackLabel,
  onCancel,
  cancelling = false,
}: ProgressBarProps) {
  const label = progress ? STAGE_LABELS[progress.stage] : fallbackLabel;
  const message = progress?.message;
  const percent = progress?.percent ?? null;
  const determinate = typeof percent === "number";

  return (
    <div className="progress-block">
      <div className="progress-header">
        <span className="progress-label">{label}</span>
        <button
          type="button"
          className="cancel-button"
          onClick={onCancel}
          disabled={cancelling}
        >
          {cancelling ? "Cancelling..." : "Cancel"}
        </button>
      </div>
      <div
        className={`progress-track${determinate ? "" : " indeterminate"}`}
        role="progressbar"
        aria-valuenow={determinate ? Math.round(percent) : undefined}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        <div
          className="progress-fill"
          style={
            determinate ? { width: `${Math.min(100, Math.max(0, percent))}%` } : undefined
          }
        />
      </div>
      {message && <p className="progress-message">{message}</p>}
    </div>
  );
}
