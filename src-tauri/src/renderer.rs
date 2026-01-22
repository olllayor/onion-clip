use serde::{Serialize, Deserialize};
use tauri::command;
use crate::transcription::WordTiming;
use crate::cinematographer::CropCoordinate;
use std::fs;
use std::io::Write;

#[derive(Serialize, Deserialize, Debug)]
pub struct RenderConfig {
    pub video_path: String,
    pub start_time: f32,
    pub end_time: f32,
    pub words: Vec<WordTiming>,
    pub crop_coords: Vec<CropCoordinate>,
}

/// Convert seconds to ASS timestamp format (h:mm:ss.cc)
fn seconds_to_ass_time(seconds: f32) -> String {
    let hours = (seconds / 3600.0) as u32;
    let minutes = ((seconds % 3600.0) / 60.0) as u32;
    let secs = (seconds % 60.0) as u32;
    let centisecs = ((seconds % 1.0) * 100.0) as u32;
    format!("{}:{:02}:{:02}.{:02}", hours, minutes, secs, centisecs)
}

/// Generate ASS subtitle file with Karaoke effects
fn generate_ass_subtitles(
    words: Vec<WordTiming>,
    start_offset: f32,
) -> Result<String, String> {
    let mut ass_content = String::from(
        "[Script Info]\n\
        Title: Onion Clip Captions\n\
        ScriptType: v4.00+\n\
        WrapStyle: 0\n\
        PlayResX: 1080\n\
        PlayResY: 1920\n\n\
        [V4+ Styles]\n\
        Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
        Style: Default,Arial,70,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,-1,0,0,0,100,100,0,0,1,3,0,2,30,30,180,1\n\n\
        [Events]\n\
        Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );
    
    // Group words into phrases (every 3-5 words or by sentence)
    let mut current_phrase = Vec::new();
    let mut phrases = Vec::new();
    
    for word in words {
        current_phrase.push(word.clone());
        
        // End phrase on punctuation or after 5 words
        let ends_sentence = word.word.trim_end().ends_with('.') 
            || word.word.trim_end().ends_with('?') 
            || word.word.trim_end().ends_with('!');
        
        if ends_sentence || current_phrase.len() >= 5 {
            phrases.push(current_phrase.clone());
            current_phrase.clear();
        }
    }
    
    // Add remaining words
    if !current_phrase.is_empty() {
        phrases.push(current_phrase);
    }
    
    // Generate dialogue lines
    for phrase in phrases {
        if phrase.is_empty() {
            continue;
        }
        
        let phrase_start = phrase.first().unwrap().start - start_offset;
        let phrase_end = phrase.last().unwrap().end - start_offset;
        
        let start_time = seconds_to_ass_time(phrase_start);
        let end_time = seconds_to_ass_time(phrase_end);
        
        // Build Karaoke text with timing
        let mut karaoke_text = String::new();
        for (i, word) in phrase.iter().enumerate() {
            let duration_cs = ((word.end - word.start) * 100.0) as u32;
            
            if i > 0 {
                karaoke_text.push(' ');
            }
            
            // Use \k for Karaoke effect (fills text progressively)
            karaoke_text.push_str(&format!("{{\\k{}}}{}", duration_cs, word.word.trim()));
        }
        
        ass_content.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            start_time, end_time, karaoke_text
        ));
    }
    
    Ok(ass_content)
}

/// Generate simplified crop filter using segmented linear interpolation
fn generate_crop_filter_simple(coords: &[CropCoordinate], start_time: f32, duration: f32) -> String {
    // Use simplified segmented approach: divide into 10 segments with linear interpolation
    let segments = 10;
    let mut x_expr = String::new();
    let mut y_expr = String::new();
    
    for i in 0..segments {
        let t_start = (i as f32 / segments as f32) * duration;
        let t_end = ((i + 1) as f32 / segments as f32) * duration;
        let abs_t_start = t_start + start_time;
        let abs_t_end = t_end + start_time;
        
        // Find crop coordinates at these times
        let (x1, y1) = find_crop_at_time(coords, abs_t_start, start_time);
        let (x2, y2) = find_crop_at_time(coords, abs_t_end, start_time);
        
        let x_segment = if x2 != x1 {
            format!("{}+{}*(t-{})", x1, x2 - x1, t_start)
        } else {
            x1.to_string()
        };
        
        let y_segment = if y2 != y1 {
            format!("{}+{}*(t-{})", y1, y2 - y1, t_start)
        } else {
            y1.to_string()
        };
        
        if i > 0 {
            x_expr.push('+');
            y_expr.push('+');
        }
        
        x_expr.push_str(&format!("if(between(t,{},{}),{},0)", t_start, t_end, x_segment));
        y_expr.push_str(&format!("if(between(t,{},{}),{},0)", t_start, t_end, y_segment));
    }
    
    format!("crop=1080:1920:x='({})':y='({})'", x_expr, y_expr)
}

/// Find crop coordinates at a specific time by interpolating
fn find_crop_at_time(coords: &[CropCoordinate], target_time: f32, _clip_start_time: f32) -> (f32, f32) {
    if coords.is_empty() {
        return (0.0, 0.0);
    }
    
    if coords.len() == 1 {
        return (coords[0].x as f32, coords[0].y as f32);
    }
    
    // Find the segment containing this time
    for i in 0..coords.len() - 1 {
        let current = &coords[i];
        let next = &coords[i + 1];
        
        if target_time >= current.timestamp && target_time <= next.timestamp {
            // Interpolate
            let dt = next.timestamp - current.timestamp;
            if dt > 0.01 {
                let ratio = (target_time - current.timestamp) / dt;
                let x = current.x as f32 + (next.x as f32 - current.x as f32) * ratio;
                let y = current.y as f32 + (next.y as f32 - current.y as f32) * ratio;
                return (x, y);
            } else {
                return (current.x as f32, current.y as f32);
            }
        }
    }
    
    // If time is beyond the last coordinate, return the last one
    let last = coords.last().unwrap();
    (last.x as f32, last.y as f32)
}



#[command]
pub async fn render_clip(config: RenderConfig) -> Result<String, String> {
    println!("Rendering clip: {}s - {}s", config.start_time, config.end_time);
    
    let duration = config.end_time - config.start_time;
    
    // 1. Check for available filters using ffmpeg-full
    let ffmpeg_path = "/opt/homebrew/opt/ffmpeg-full/bin/ffmpeg";
    
    // Verify ffmpeg exists before proceeding
    if !std::path::Path::new(ffmpeg_path).exists() {
        return Err("FFmpeg not found. Please install ffmpeg-full: brew install ffmpeg-full".to_string());
    }
    
    let filters_output = tokio::process::Command::new(ffmpeg_path)
        .arg("-filters")
        .output()
        .await
        .map_err(|e| format!("Failed to check ffmpeg filters: {}", e))?;
    
    let filters_str = String::from_utf8_lossy(&filters_output.stdout);
    let has_ass = filters_str.contains(" ass ");
    let has_subtitles = filters_str.contains(" subtitles ");
    
    println!("Using FFmpeg-full with libass support");
    println!("Filter support - ass: {}, subtitles: {}", has_ass, has_subtitles);

    // 2. Prepare output paths
    // Use user's Downloads folder to avoid permission issues and dev watcher loops
    let output_dir = dirs::download_dir()
        .unwrap_or_else(|| std::env::current_dir().unwrap())
        .join("OnionClipExports");
    
    fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;
    
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    
    let output_path = output_dir.join(format!("clip_{}.mp4", timestamp));

    // 3. Generate ASS subtitle file
    // We always generate it. If we can't burn it, we save it as a sidecar.
    let ass_content = generate_ass_subtitles(config.words, config.start_time)?;
    let mut burn_subtitles = false;
    let mut sidecar_path = None;
    let mut temp_ass_path = None;
    let mut ass_filter_path = String::new();

    if has_ass || has_subtitles {
        // Create temp file for burning
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join(format!("onion_captions_{}.ass", timestamp));
        let mut file = fs::File::create(&path).map_err(|e| e.to_string())?;
        file.write_all(ass_content.as_bytes()).map_err(|e| e.to_string())?;
        
        ass_filter_path = path.to_string_lossy()
            .replace('\\', "/")
            .replace(':', "\\:");
        
        temp_ass_path = Some(path);
        burn_subtitles = true;
    } else {
        // Save as sidecar
        let path = output_dir.join(format!("clip_{}.ass", timestamp));
        let mut file = fs::File::create(&path).map_err(|e| e.to_string())?;
        file.write_all(ass_content.as_bytes()).map_err(|e| e.to_string())?;
        sidecar_path = Some(path);
        println!("Skipping subtitle burning: filter not supported. Saved sidecar file.");
    }
    
    // 4. Generate crop filter with simpler interpolation using sendcmd
    let crop_filter = if config.crop_coords.is_empty() {
        format!("crop=1080:1920:x='(iw-1080)/2':y='(ih-1920)/2'")
    } else {
        // Simplified approach: generate sendcmd file for precise control
        // This is more efficient than complex nested if expressions
        generate_crop_filter_simple(&config.crop_coords, config.start_time, duration)
    };
    
    // 5. Build final filter chain
    // Scale to height 1920 first to ensure we have enough pixels for the 1080x1920 crop
    let mut vf_chain = format!("scale=-1:1920,{}", crop_filter);
    if burn_subtitles {
        if has_ass {
            vf_chain.push_str(&format!(",ass=filename='{}'", ass_filter_path));
        } else if has_subtitles {
            vf_chain.push_str(&format!(",subtitles=filename='{}'", ass_filter_path));
        }
    }
    
    println!("Final VF chain length: {}", vf_chain.len());
    
    // 6. Render video with FFmpeg
    let mut command = tokio::process::Command::new(ffmpeg_path);
    command
        .arg("-ss").arg(config.start_time.to_string())
        .arg("-i").arg(&config.video_path)
        .arg("-t").arg(duration.to_string())
        .arg("-vf").arg(&vf_chain)
        .arg("-c:v").arg("h264_videotoolbox")
        .arg("-b:v").arg("8M")
        .arg("-profile:v").arg("high")
        .arg("-level").arg("4.0")
        .arg("-g").arg("60")
        .arg("-c:a").arg("aac")
        .arg("-b:a").arg("192k")
        .arg("-movflags").arg("+faststart")
        .arg("-y")
        .arg(&output_path);
    
    let output = command.output()
        .await
        .map_err(|e| format!("Failed to execute ffmpeg: {}", e))?;
    
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("FFmpeg failed: {}", stderr));
    }
    
    // Cleanup temp ASS file
    if let Some(path) = temp_ass_path {
        let _ = fs::remove_file(path);
    }
    
    println!("Video saved to: {:?}", output_path);
    
    let mut message = output_path.to_string_lossy().to_string();
    if let Some(sidecar) = sidecar_path {
        message.push_str(&format!(" (Captions saved to sidecar file: {})", sidecar.file_name().unwrap().to_string_lossy()));
    }
    
    Ok(message)
}
