use tauri::Manager;

mod analysis;
mod cinematographer;
mod events;
mod geometry;
mod ingestion;
mod jobs;
mod path_resolver;
mod renderer;
mod secrets;
mod transcription;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(jobs::JobRegistry::default())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                // Vibrancy is cosmetic: log and carry on rather than aborting startup.
                if let Some(window) = app.get_webview_window("main") {
                    if let Err(e) =
                        apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, None, None)
                    {
                        eprintln!("failed to apply window vibrancy: {e}");
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ingestion::download_video,
            transcription::ensure_model_exists,
            transcription::transcribe_audio,
            analysis::analyze_clips,
            cinematographer::analyze_crop,
            renderer::render_clip,
            jobs::cancel_job,
            secrets::save_api_key,
            secrets::load_api_key,
            secrets::delete_api_key,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
