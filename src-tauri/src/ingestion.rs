use tauri::command;
use std::process::Command;
use std::path::PathBuf;

#[command]
pub async fn download_video(url: String) -> Result<String, String> {
    println!("Attempting to download video from URL: {}", url);

    // TODO: Determine a better download location, maybe app_data or a user-selected folder.
    // For now, using a 'downloads' folder in the current execution path.
    let output_path = PathBuf::from("downloads");
    if !output_path.exists() {
        std::fs::create_dir(&output_path).map_err(|e| e.to_string())?;
    }

    // Configure the filename template to avoid conflicts
    // %(title)s.%(ext)s is standard
    let output_template = output_path.join("%(title)s.%(ext)s");

    let output = Command::new("yt-dlp")
        .arg("-f")
        .arg("bestvideo+bestaudio/best") // Download best quality
        .arg("--write-auto-sub")         // Download auto-generated captions
        .arg("--write-sub")              // Download manual captions
        .arg("--sub-lang")
        .arg("en")                       // Target specific English transcript
        .arg("--convert-subs")
        .arg("srt")                      // Convert to SRT
        .arg("-o")
        .arg(output_template.to_str().unwrap())
        .arg(&url)
        .output()
        .map_err(|e| format!("Failed to execute yt-dlp: {}", e))?;

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        println!("Download successful: {}", stdout);
        // We could return the specific filename parsed from stdout, but for now just success.
        Ok("Download completed successfully".to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("yt-dlp failed: {}", stderr))
    }
}
