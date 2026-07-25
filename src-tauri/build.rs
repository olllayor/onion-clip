fn main() {
    // Native binaries (ffmpeg, ffprobe, the Swift face-detector) are NOT fetched
    // or compiled here. They are large (tens of MB each) and platform/arch
    // specific (macOS arm64/x86_64), so baking their acquisition into every
    // `cargo build`/`cargo check` would slow down all Rust iteration and
    // require network access or a Swift toolchain just to typecheck the crate.
    // Instead they are produced out-of-band, once, before packaging:
    //   - `scripts/fetch-binaries.sh`      downloads static ffmpeg/ffprobe
    //   - `scripts/build-face-detector.sh` compiles the universal face-detector
    // Both scripts place their output in `src-tauri/binaries/`, which is what
    // `tauri.conf.json`'s `bundle.resources` maps into `Resources/bin/` and what
    // `path_resolver::resolve_bin` looks for first at runtime.
    tauri_build::build()
}
