#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod destination;
mod encoder;
mod library;

use std::path::PathBuf;
use std::sync::Mutex;

use audio::{CaptureOptions, Recorder};
use library::Library;
use tauri::{Manager, State, WebviewWindow, WindowEvent};

#[tauri::command]
async fn devices() -> Result<audio::Devices, String> {
    tauri::async_runtime::spawn_blocking(audio::devices)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn settings(library: State<'_, Library>) -> Result<library::Settings, String> {
    library.settings()
}

#[tauri::command]
fn choose_folder(
    window: WebviewWindow,
    library: State<'_, Library>,
) -> Result<Option<PathBuf>, String> {
    let folder = library.settings()?.folder;
    destination::choose_folder(window, &folder)?
        .map(|path| library.set_folder(Some(&path)))
        .transpose()
}

#[tauri::command]
fn reset_folder(library: State<'_, Library>) -> Result<PathBuf, String> {
    library.set_folder(None)
}

#[tauri::command]
fn set_capture_options(library: State<'_, Library>, options: CaptureOptions) -> Result<(), String> {
    library.set_capture_options(&options)
}

#[tauri::command]
fn open_folder(library: State<'_, Library>) -> Result<(), String> {
    destination::open_folder(&library.settings()?.folder)
}

#[tauri::command]
fn history(
    library: State<'_, Library>,
    before: Option<i64>,
    search: String,
) -> Result<library::History, String> {
    library.history(before, &search)
}

#[tauri::command]
fn playback_file(
    window: WebviewWindow,
    library: State<'_, Library>,
    id: i64,
) -> Result<PathBuf, String> {
    let path = library.recording_path(id)?;
    if !path.is_file() {
        return Err("File non trovato. Potrebbe essere stato spostato o eliminato.".into());
    }
    window
        .asset_protocol_scope()
        .allow_file(&path)
        .map_err(|error| error.to_string())?;
    Ok(path)
}

#[tauri::command]
fn recording_folder(library: State<'_, Library>, id: i64) -> Result<(), String> {
    let path = library.recording_path(id)?;
    let folder = path
        .parent()
        .filter(|parent| parent.is_dir())
        .ok_or_else(|| "La cartella della registrazione non è più disponibile.".to_string())?;
    destination::open_folder(folder)
}

#[tauri::command]
fn remove_from_history(library: State<'_, Library>, id: i64) -> Result<(), String> {
    library.remove(id)
}

#[tauri::command]
fn start_recording(
    window: WebviewWindow,
    recorder: State<'_, Mutex<Recorder>>,
    library: State<'_, Library>,
    options: CaptureOptions,
) -> Result<(), String> {
    let folder = library.settings()?.folder;
    recorder.lock().unwrap().start(window, folder, options)
}

#[tauri::command]
fn stop_recording(recorder: State<'_, Mutex<Recorder>>) {
    recorder.lock().unwrap().request_stop(false);
}

#[tauri::command]
fn recording_status(recorder: State<'_, Mutex<Recorder>>) -> audio::Status {
    recorder.lock().unwrap().status()
}

fn main() {
    tauri::Builder::default()
        .manage(Mutex::new(Recorder::default()))
        .setup(|app| {
            app.manage(Library::open(app.handle())?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            devices,
            settings,
            choose_folder,
            reset_folder,
            set_capture_options,
            open_folder,
            history,
            playback_file,
            recording_folder,
            remove_from_history,
            start_recording,
            stop_recording,
            recording_status
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let recorder = window.state::<Mutex<Recorder>>();
                if recorder.lock().unwrap().request_stop(true) {
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("Impossibile avviare Audio PC");
}
