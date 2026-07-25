import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { Progress } from "../types";
import { PROGRESS_EVENT } from "../types";

interface LatestEvent {
  jobId: string;
  progress: Progress;
}

/**
 * Subscribes to `onion://progress` events for a single job.
 *
 * `listen()` resolves asynchronously with an unlisten function. If the
 * component unmounts (or `jobId` changes) before that promise settles, we
 * must not skip the cleanup - we chain `.then(unlisten)` so the listener is
 * always torn down once it exists, whichever order the promise and the
 * effect cleanup happen to run in.
 *
 * The last received event is stored alongside the job id it belongs to, and
 * the hook only returns it when that id still matches the current `jobId`.
 * That way a stale event from a previous job can never leak into a new
 * job's progress display, without needing an extra synchronous `setState`
 * reset at the top of the effect.
 */
export function useProgress(jobId: string | null): Progress | null {
  const [latest, setLatest] = useState<LatestEvent | null>(null);

  useEffect(() => {
    if (!jobId) return;

    const unlistenPromise = listen<Progress>(PROGRESS_EVENT, (event) => {
      if (event.payload.job_id === jobId) {
        setLatest({ jobId, progress: event.payload });
      }
    });

    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [jobId]);

  return latest && latest.jobId === jobId ? latest.progress : null;
}
