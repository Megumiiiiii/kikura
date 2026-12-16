// Kikura desktop / mobile shell — renders the same UI that the web build uses.
// The Rust core (`kikura-core`) is linked in so future commands can run ingest
// and the Savant analysis locally without leaving the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use kikura_core::model::Archive;
use tauri::Manager;

#[tauri::command]
fn archive_episode_count(json: String) -> Result<usize, String> {
    serde_json::from_str::<Archive>(&json)
        .map(|a| a.episodes.len())
        .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![archive_episode_count])
        .setup(|app| {
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Kikura");
}

fn main() {
    run();
}
