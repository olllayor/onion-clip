# Onion Clip — User Guide

Onion Clip turns any YouTube video into polished 9:16 vertical clips (TikTok / Reels /
Shorts) with automatic face-framing and karaoke captions. It downloads a video, transcribes
it locally, asks an AI to find the most viral moments, tracks faces to keep the subject in
frame, and renders a captioned clip — all on your Mac.

> **Platform:** macOS only (uses Apple Vision for face tracking and VideoToolbox for encoding).

---

## 1. Prerequisites

- **macOS** (Apple Silicon or Intel).
- **Rust** toolchain — https://rustup.rs
- **Node.js 18+** and **pnpm** (`npm i -g pnpm`)
- **yt-dlp** on your `PATH` (used to download videos):
  ```bash
  brew install yt-dlp
  # or: pip install yt-dlp
  ```
- An **OpenAI API key** (`sk-...`) for clip suggestions. Get one at
  https://platform.openai.com/api-keys

> ffmpeg/ffprobe and the face-detection binary are resolved **bundled-first**: a packaged
> `.app` built via `pnpm tauri build` (after running `./scripts/fetch-binaries.sh` and
> `./scripts/build-face-detector.sh`) ships them under `Resources/bin/` and needs nothing
> else installed. Running from a dev checkout (`pnpm tauri dev`) without having run the
> fetch script falls back to a system install — install ffmpeg yourself (`brew install
ffmpeg`) in that case, or the download/transcribe/render steps will fail with a "binary
> not found" error listing every location that was checked.

---

## 2. Install & run (development)

```bash
# from the project root
pnpm install
pnpm tauri dev
```

The app window opens automatically. The first launch also downloads the Whisper speech
model (~140 MB) into the app's data folder — it is **not** bundled with the app itself, so
this happens once (needs network access) and is cached afterwards.

---

## 3. Using Onion Clip

The whole workflow happens in a single window with a live status area.

### Step 1 — Paste a YouTube URL

Paste a YouTube link into the input and click **Start Ingestion**. Onion Clip will:

1. Download the best MP4 to `~/Downloads/OnionClipDownloads`.
2. Download/verify the local Whisper model.
3. Transcribe the audio locally into word-level timestamps.

The status line shows progress ("Downloading…", "Transcribing…"). When done you'll see a
**Ready for Editing** badge and a preview of the transcript words.

> **Cancelling:** every stage (download, model check, transcribe, analyze, crop, render)
> runs as a cancellable job — a **Cancel** action stops the active stage immediately,
> killing the underlying `yt-dlp`/`ffmpeg` process rather than waiting for it to finish.
> A cancelled stage reports a neutral "cancelled" status, not an error.

### Step 2 — Find viral clips

1. Enter your **OpenAI API key** in the password field. It's saved to the **macOS
   Keychain** (service `com.ollayor.onionclip`), not to the browser's localStorage — the
   key never touches the webview's storage or JavaScript context after you save it, and
   only its presence (not the value) is ever reported back to the UI. An option to remove
   the stored key clears it from the Keychain.
2. Click **🎬 Find Viral Clips**.

The AI returns 3–5 suggestions, each with a virality score, a reason, and tags.

### Step 3 — Analyze crop (face tracking)

For each suggestion, click **🎯 Analyze Crop**. Onion Clip extracts frames from that
segment, runs Apple Vision face detection, and computes smooth 9:16 crop keyframes that
keep the subject centered. The button turns into **✅ Crop Ready** when finished.

> If a segment has no detectable face, you'll get an error — pick a different suggestion or
> one where a face is clearly visible.

### Step 4 — Export the video

Once a clip's crop is ready, click **🚀 Export Video**. Onion Clip renders a 1080×1920
vertical MP4 with burned-in karaoke captions and saves it to:

```
~/Downloads/OnionClipExports/clip_<timestamp>.mp4
```

The status line shows the final file path when done.

---

## 4. Tips & troubleshooting

- **No audio / download fails:** make sure `yt-dlp` is installed and on your `PATH`
  (`yt-dlp --version`).
- **Transcription is English-only:** the downloaded model is `ggml-base.en` — non-English
  speech won't transcribe accurately.
- **"Required binary `ffmpeg`/`ffprobe`/`yt-dlp` was not found" errors:** binaries are
  resolved bundled-first (`Resources/bin` in a packaged `.app`), then from common system
  locations (`/opt/homebrew/bin`, `/usr/local/bin`, …) and `$PATH`. The error message lists
  every location that was checked. For a dev checkout, either install the missing tool via
  Homebrew or run `./scripts/fetch-binaries.sh` (ffmpeg/ffprobe) so the bundled-first lookup
  succeeds without a system install.
- **API errors:** double-check your OpenAI key and that your account has access to
  `gpt-4o-mini`.
- **Start over:** after a successful run, click **Start New Link** to clear the current
  session.

---

## 5. Building a distributable app

```bash
./scripts/fetch-binaries.sh          # downloads ffmpeg/ffprobe into src-tauri/binaries/
./scripts/build-face-detector.sh     # only needed if face-detector.swift changed
pnpm tauri build
```

The bundled `.app` (with ffmpeg, ffprobe, and face-detector included, fetched/built by the
scripts above) is produced under `src-tauri/target/release/bundle/`. Copy it to
Applications and run it — no Homebrew or external ffmpeg required. `yt-dlp` is still
resolved from the system `PATH` at runtime; it is not fetched by these scripts.
