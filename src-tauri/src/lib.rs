use tauri::Manager;
// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

mod ingestion;
mod transcription;
mod analysis;
mod cinematographer;
mod renderer;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                let window = app.get_webview_window("main").unwrap();
                apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, None, None)
                    .expect("Unsupported platform! 'apply_vibrancy' is only supported on macOS");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            greet, 
            ingestion::download_video,
            transcription::ensure_model_exists,
            transcription::transcribe_audio,
            analysis::analyze_clips,
            cinematographer::analyze_crop,
            renderer::render_clip
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
