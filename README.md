# Onion Clip

Onion Clip turns a long-form YouTube video into short, vertical (9:16) clips for
TikTok/Reels/Shorts: it downloads the source video, transcribes it locally
with Whisper, asks an AI model to find the most engaging moments, tracks faces
with Apple Vision to keep the subject in frame, and renders a captioned
vertical MP4.

For a full walkthrough of the UI, see [USER_GUIDE.md](USER_GUIDE.md).

## Platform

**macOS only, Apple Silicon.** The pipeline depends on Apple's Vision
framework (face detection) and VideoToolbox (hardware encoding), and the
bundled face-detector binary and release build targets are Apple Silicon
(`arm64-apple-macos11`); see `scripts/build-face-detector.sh` if you need an
Intel slice as well.

## Prerequisites

- **Rust** toolchain — https://rustup.rs
- **Node.js 18+** and **pnpm** (`npm i -g pnpm`)
- **yt-dlp**, resolved bundled-first and then from your system `PATH`
  (`/opt/homebrew/bin`, `/usr/local/bin`, etc. — see
  `src-tauri/src/path_resolver.rs`). Not currently fetched by
  `scripts/fetch-binaries.sh`, so install it yourself for `pnpm tauri dev`:
  ```bash
  brew install yt-dlp
  ```
- An **OpenAI API key** for the clip-suggestion step, stored in the macOS
  Keychain (never in the webview) after you paste it into the app once.
- Xcode / Xcode Command Line Tools, if you intend to rebuild the face-detector
  binary from source (`scripts/build-face-detector.sh` needs `swiftc` and
  `lipo`).

## Quick start

```bash
pnpm install
./scripts/fetch-binaries.sh   # downloads ffmpeg/ffprobe into src-tauri/binaries/
pnpm tauri dev
```

`scripts/fetch-binaries.sh` downloads static ffmpeg/ffprobe builds into
`src-tauri/binaries/`, which `tauri.conf.json` bundles into the app's
`Resources/bin/` at build time. `src-tauri/src/path_resolver.rs` looks there
first at runtime and falls back to a system install, so a plain `pnpm tauri
dev` still works even before you run the fetch script — as long as ffmpeg and
ffprobe are already on your `PATH` (e.g. via `brew install ffmpeg`).

The bundled face-detector binary at `src-tauri/binaries/face-detector` is
already checked into a working state; run `./scripts/build-face-detector.sh`
only if you change `src-tauri/swift-vision/face-detector.swift` and need to
rebuild the universal (arm64 + x86_64) binary.

## How the pipeline fits together

Each stage is a Tauri command in `src-tauri/src/`, driven by a `jobId` the
frontend generates so any stage can be cancelled mid-flight
(`src-tauri/src/jobs.rs`) and reports progress over a single event
(`src-tauri/src/events.rs`, `onion://progress`):

| Stage         | Command               | Module               |
| ------------- | --------------------- | -------------------- |
| Download      | `download_video`      | `ingestion.rs`       |
| Model check   | `ensure_model_exists` | `transcription.rs`   |
| Transcribe    | `transcribe_audio`    | `transcription.rs`   |
| Analyze       | `analyze_clips`       | `analysis.rs`        |
| Crop planning | `analyze_crop`        | `cinematographer.rs` |
| Render        | `render_clip`         | `renderer.rs`        |

`src/lib/api.ts` is the single place in the frontend that calls `invoke` —
every Rust command signature change should only ever require updating that
one file.

## Where output lands

- Downloaded source videos: `~/Downloads/OnionClipDownloads/`
- Rendered clips: `~/Downloads/OnionClipExports/`
- Whisper model (downloaded on first run, not bundled): the app's data
  directory, resolved by `path_resolver::model_dir`.

## Building a distributable app

```bash
./scripts/fetch-binaries.sh
./scripts/build-face-detector.sh   # only if face-detector.swift changed
pnpm tauri build
```

This produces a `.app`/`.dmg` under `src-tauri/target/release/bundle/` with
ffmpeg, ffprobe, and the face-detector binary bundled in — `yt-dlp` is still
resolved from the system `PATH` at runtime.
