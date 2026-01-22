use serde::{Serialize, Deserialize};
use tauri::command;
use std::fs;

const FFMPEG_PATH: &str = "/opt/homebrew/opt/ffmpeg-full/bin/ffmpeg";
const FFPROBE_PATH: &str = "/opt/homebrew/opt/ffmpeg-full/bin/ffprobe";

fn verify_ffmpeg_tools() -> Result<(), String> {
    if !std::path::Path::new(FFMPEG_PATH).exists() {
        return Err(format!("FFmpeg not found at {}. Please install: brew install ffmpeg-full", FFMPEG_PATH));
    }
    if !std::path::Path::new(FFPROBE_PATH).exists() {
        return Err(format!("FFprobe not found at {}. Please install: brew install ffmpeg-full", FFPROBE_PATH));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FaceDetection {
    pub timestamp: f32,
    pub x: f32,          // normalized 0.0-1.0
    pub y: f32,          // normalized 0.0-1.0
    pub width: f32,
    pub height: f32,
    pub confidence: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CropCoordinate {
    pub timestamp: f32,
    pub x: i32,          // pixel coordinates
    pub y: i32,
    pub width: i32,      // target: 1080
    pub height: i32,     // target: 1920
}

#[derive(Serialize, Deserialize)]
struct SwiftFaceResult {
    faces: Vec<SwiftFace>,
}

#[derive(Serialize, Deserialize)]
struct SwiftFace {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    confidence: f64,
}

/// Extract frames from video at 2fps (every 0.5 seconds)
async fn extract_frames(
    video_path: &str,
    start_time: f32,
    end_time: f32,
) -> Result<Vec<(f32, String)>, String> {
    let temp_dir = std::env::temp_dir().join("onion_frames");
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    
    // Clear old frames
    if temp_dir.exists() {
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    }
    
    let duration = end_time - start_time;
    let output_pattern = temp_dir.join("frame_%04d.png");
    
    // Extract frames at 5fps (every 0.2s) for better tracking
    let output = tokio::process::Command::new(FFMPEG_PATH)
        .arg("-ss").arg(start_time.to_string())
        .arg("-i").arg(video_path)
        .arg("-t").arg(duration.to_string())
        .arg("-vf").arg("fps=5")  // 5 frames per second for smoother tracking
        .arg("-q:v").arg("2")     // High quality
        .arg(output_pattern.to_str().unwrap())
        .output()
        .await
        .map_err(|e| format!("Failed to execute ffmpeg: {}", e))?;
    
    if !output.status.success() {
        return Err(format!("FFmpeg failed: {}", String::from_utf8_lossy(&output.stderr)));
    }
    
    // Collect frame paths with timestamps
    let mut frames = Vec::new();
    let mut current_time = start_time;
    
    let mut entries: Vec<_> = fs::read_dir(&temp_dir).map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .collect();
    
    entries.sort_by_key(|e| e.path());

    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("png") {
            frames.push((current_time, path.to_string_lossy().to_string()));
            current_time += 0.2;  // Increment by 0.2s (5fps)
        }
    }
    
    Ok(frames)
}

/// Detect faces in a single frame using Swift binary
fn detect_face_in_frame(frame_path: &str, swift_binary: &str) -> Result<Option<SwiftFace>, String> {
    let output = std::process::Command::new(swift_binary)
        .arg(frame_path)
        .output()
        .map_err(|e| format!("Failed to execute face detector: {}", e))?;
    
    if !output.status.success() {
        eprintln!("Face detector failed for frame: {}", frame_path);
        return Ok(None);
    }
    
    let json_str = String::from_utf8_lossy(&output.stdout);
    let result: SwiftFaceResult = serde_json::from_str(&json_str)
        .map_err(|e| format!("Failed to parse face detection JSON: {}", e))?;
    
    // Return the first (largest) face or None
    Ok(result.faces.into_iter().next())
}

/// Smooth face coordinates using adaptive exponential moving average
/// Adapts smoothing based on movement velocity for better responsiveness
fn smooth_coordinates(detections: Vec<FaceDetection>, base_alpha: f32) -> Vec<FaceDetection> {
    if detections.is_empty() {
        return detections;
    }
    
    let mut smoothed = Vec::new();
    let mut prev = detections[0].clone();
    smoothed.push(prev.clone());
    
    for i in 1..detections.len() {
        let current = &detections[i];
        
        // Calculate movement velocity (Euclidean distance between centers)
        let prev_center_x = prev.x + prev.width / 2.0;
        let prev_center_y = prev.y + prev.height / 2.0;
        let curr_center_x = current.x + current.width / 2.0;
        let curr_center_y = current.y + current.height / 2.0;
        
        let dx = curr_center_x - prev_center_x;
        let dy = curr_center_y - prev_center_y;
        let velocity = (dx * dx + dy * dy).sqrt();
        
        // Adaptive alpha: higher velocity = more responsive, lower velocity = smoother
        // Base alpha 0.1 for smooth movement, increase to 0.3 for fast movement
        let adaptive_alpha = if velocity > 0.02 {
            0.3
        } else if velocity > 0.01 {
            0.2
        } else {
            base_alpha
        };
        
        // Exponential moving average: smoothed = prev * (1-α) + current * α
        let smooth_x = prev.x * (1.0 - adaptive_alpha) + current.x * adaptive_alpha;
        let smooth_y = prev.y * (1.0 - adaptive_alpha) + current.y * adaptive_alpha;
        let smooth_w = prev.width * (1.0 - adaptive_alpha) + current.width * adaptive_alpha;
        let smooth_h = prev.height * (1.0 - adaptive_alpha) + current.height * adaptive_alpha;
        
        let smoothed_face = FaceDetection {
            timestamp: current.timestamp,
            x: smooth_x,
            y: smooth_y,
            width: smooth_w,
            height: smooth_h,
            confidence: current.confidence,
        };
        
        prev = smoothed_face.clone();
        smoothed.push(smoothed_face);
    }
    
    smoothed
}

/// Generate crop coordinates for 9:16 vertical video
fn generate_crop_coords(
    smoothed: Vec<FaceDetection>,
    video_width: u32,
    video_height: u32,
) -> Vec<CropCoordinate> {
    const TARGET_WIDTH: i32 = 1080;
    const TARGET_HEIGHT: i32 = 1920;
    
    smoothed.into_iter().map(|face| {
        // Face center in pixels
        let face_center_x = (face.x + face.width / 2.0) * video_width as f32;
        let face_center_y = (face.y + face.height / 2.0) * video_height as f32;
        
        // Calculate crop x (centered on face horizontally)
        let mut crop_x = (face_center_x - (TARGET_WIDTH as f32 / 2.0)) as i32;
        crop_x = crop_x.max(0).min((video_width as i32) - TARGET_WIDTH);
        
        // Calculate crop y (face positioned in upper third for headroom)
        let mut crop_y = (face_center_y - (TARGET_HEIGHT as f32 / 3.0)) as i32;
        crop_y = crop_y.max(0).min((video_height as i32) - TARGET_HEIGHT);
        
        CropCoordinate {
            timestamp: face.timestamp,
            x: crop_x,
            y: crop_y,
            width: TARGET_WIDTH,
            height: TARGET_HEIGHT,
        }
    }).collect()
}

#[command]
pub async fn analyze_crop(
    video_path: String,
    start_time: f32,
    end_time: f32,
) -> Result<Vec<CropCoordinate>, String> {
    println!("Analyzing crop for {}s clip starting at {}s", end_time - start_time, start_time);
    
    // Verify ffmpeg tools are available
    verify_ffmpeg_tools()?;
    
    // 1. Extract frames
    let frames = extract_frames(&video_path, start_time, end_time).await?;
    println!("Extracted {} frames", frames.len());
    
    // 2. Get Swift binary path
    let swift_binary = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .join("swift-vision")
        .join("face-detector");
    
    if !swift_binary.exists() {
        return Err(format!("Face detector binary not found at {:?}", swift_binary));
    }
    
    // 3. Detect faces in each frame
    let mut detections = Vec::new();
    for (timestamp, frame_path) in &frames {
        if let Some(face) = detect_face_in_frame(frame_path, swift_binary.to_str().unwrap())? {
            detections.push(FaceDetection {
                timestamp: *timestamp,
                x: face.x as f32,
                y: face.y as f32,
                width: face.width as f32,
                height: face.height as f32,
                confidence: face.confidence as f32,
            });
        }
    }
    
    println!("Detected faces in {} out of {} frames ({}% coverage)", 
        detections.len(), 
        frames.len(),
        (detections.len() as f32 / frames.len() as f32 * 100.0) as i32);
    
    if detections.is_empty() {
        return Err("No faces detected in video segment. Try a different clip or ensure face is visible.".to_string());
    }
    
    // 4. Smooth coordinates with adaptive alpha (base 0.1)
    let smoothed = smooth_coordinates(detections, 0.1);
    println!("Applied adaptive smoothing to {} detections", smoothed.len());
    
    // 5. Get video dimensions (use ffprobe)
    let probe_output = tokio::process::Command::new(FFPROBE_PATH)
        .args(&[
            "-v", "error",
            "-select_streams", "v:0",
            "-show_entries", "stream=width,height",
            "-of", "csv=s=x:p=0",
            &video_path
        ])
        .output()
        .await
        .map_err(|e| format!("Failed to execute ffprobe: {}", e))?;
    
    let dimensions = String::from_utf8_lossy(&probe_output.stdout);
    let parts: Vec<&str> = dimensions.trim().split('x').collect();
    let video_width: u32 = parts.get(0).and_then(|s| s.parse().ok()).unwrap_or(1920);
    let video_height: u32 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(1080);
    
    println!("Video dimensions: {}x{}", video_width, video_height);
    
    // Scale dimensions to height 1920 for crop calculation
    // This matches the scale=-1:1920 filter in the renderer
    let scale_factor = 1920.0 / video_height as f32;
    let scaled_width = (video_width as f32 * scale_factor) as u32;
    let scaled_height = 1920;
    
    println!("Calculating crops for scaled dimensions: {}x{}", scaled_width, scaled_height);
    
    // 6. Generate crop coordinates
    let coords = generate_crop_coords(smoothed, scaled_width, scaled_height);
    
    println!("Generated {} crop coordinates", coords.len());
    Ok(coords)
}
