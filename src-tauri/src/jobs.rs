//! Cancellable job registry.
//!
//! Every long-running command runs under a caller-supplied `job_id`. The registry
//! tracks a cancellation flag per job; `run_cancellable` spawns subprocesses under
//! that flag and kills them when the flag flips, so a user can abort a multi-minute
//! yt-dlp download or ffmpeg render.

use std::collections::HashMap;
use std::process::Output;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{command, State};
use tokio::process::Command;

/// Handle to a single in-flight job.
#[derive(Clone)]
pub struct Job {
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Returns `Err` if the job has been cancelled. Call at stage boundaries and
    /// inside long loops so cancellation is observed promptly.
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }
}

/// Canonical cancellation error string. The frontend matches on this to render a
/// neutral "cancelled" state rather than a red error.
pub const CANCELLED: &str = "__onion_cancelled__";

/// Process-wide registry of live jobs, stored as Tauri managed state.
#[derive(Default)]
pub struct JobRegistry {
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl JobRegistry {
    /// Register a new job. Re-registering an existing id resets its flag, which
    /// makes retrying a failed job with the same id safe.
    pub fn register(&self, job_id: &str) -> Job {
        let flag = Arc::new(AtomicBool::new(false));
        self.jobs
            .lock()
            .expect("job registry poisoned")
            .insert(job_id.to_string(), flag.clone());
        Job {
            id: job_id.to_string(),
            cancelled: flag,
        }
    }

    /// Flip a job's cancellation flag. No-op for unknown ids.
    pub fn cancel(&self, job_id: &str) {
        if let Some(flag) = self.jobs.lock().expect("job registry poisoned").get(job_id) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Drop a finished job. Always call this (including on the error path) so the
    /// map does not grow without bound.
    pub fn finish(&self, job_id: &str) {
        self.jobs.lock().expect("job registry poisoned").remove(job_id);
    }
}

/// Guard that removes a job from the registry when it goes out of scope, so the
/// error and early-return paths cannot leak entries.
pub struct JobGuard<'a> {
    registry: &'a JobRegistry,
    job: Job,
}

impl<'a> JobGuard<'a> {
    pub fn new(registry: &'a JobRegistry, job_id: &str) -> Self {
        let job = registry.register(job_id);
        Self { registry, job }
    }

    pub fn job(&self) -> &Job {
        &self.job
    }
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        self.registry.finish(&self.job.id);
    }
}

/// Spawn `cmd` and wait for it, killing the child if the job is cancelled.
///
/// Mirrors `Command::output()` semantics (stdout/stderr captured) but is
/// interruptible. Returns `Err(CANCELLED)` when aborted.
pub async fn run_cancellable(job: &Job, cmd: &mut Command) -> Result<Output, String> {
    job.check()?;

    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn process: {e}"))?;

    // Drain both pipes concurrently. A subprocess that fills the pipe buffer
    // (ffmpeg is extremely chatty on stderr) blocks forever otherwise.
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_task = tokio::spawn(read_all(out_pipe));
    let err_task = tokio::spawn(read_all(err_pipe));

    // Poll the child alongside the cancellation flag.
    let status = loop {
        tokio::select! {
            res = child.wait() => {
                break res.map_err(|e| format!("failed to wait on process: {e}"))?;
            }
            _ = tokio::time::sleep(Duration::from_millis(150)) => {
                if job.is_cancelled() {
                    let _ = child.kill().await;
                    out_task.abort();
                    err_task.abort();
                    return Err(CANCELLED.to_string());
                }
            }
        }
    };

    Ok(Output {
        status,
        stdout: out_task.await.unwrap_or_default(),
        stderr: err_task.await.unwrap_or_default(),
    })
}

/// Read a captured pipe to EOF, yielding an empty buffer on any read error.
async fn read_all<R>(pipe: Option<R>) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    if let Some(mut p) = pipe {
        let _ = p.read_to_end(&mut buf).await;
    }
    buf
}

#[command]
pub fn cancel_job(registry: State<'_, JobRegistry>, job_id: String) -> Result<(), String> {
    registry.cancel(&job_id);
    Ok(())
}
