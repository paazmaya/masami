#![forbid(unsafe_code)]

mod app_state;
mod audio;
mod commands;
mod controller;
mod error;
mod filenames;
mod recovery;
mod settings;
mod setup;
mod storage;
mod transcription;
mod tray;

use controller::{Controller, ControllerInit};
use directories::{BaseDirs, ProjectDirs};
use error::{AppError, AppResult};
use recovery::RecoveryStore;
use settings::SettingsStore;
use setup::SetupState;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use transcription::engine::TinyAsrEngine;
use transcription::models::ModelManager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Err(error) = run_app() {
        eprintln!("masami failed to start: {}", error.code);
        std::process::exit(1);
    }
}

fn run_app() -> AppResult<()> {
    let projects = ProjectDirs::from("dev", "paazmaya", "masami")
        .ok_or_else(|| AppError::new("platformDirectoriesUnavailable"))?;
    let bases = BaseDirs::new().ok_or_else(|| AppError::new("platformDirectoriesUnavailable"))?;
    let config_dir = projects.config_dir().to_owned();
    let data_dir = projects.data_dir().to_owned();
    let documents = bases.home_dir().join("Documents");
    let documents = directories::UserDirs::new()
        .and_then(|user| user.document_dir().map(ToOwned::to_owned))
        .unwrap_or(documents);
    let settings = Arc::new(SettingsStore::load(&config_dir)?);
    let recovery = Arc::new(RecoveryStore::new(&data_dir)?);
    let models = Arc::new(ModelManager::new(&data_dir)?);
    let engine: Arc<dyn transcription::engine::TranscriptionEngine> =
        Arc::new(TinyAsrEngine::new(models.clone()));
    let controller = Controller::new(ControllerInit {
        settings,
        models,
        engine,
        recovery,
        setup: SetupState::load(&data_dir)?,
        documents,
    })?;
    let log_guard = configure_logging(&data_dir)?;

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(
            |app, arguments, _cwd| {
                let should_show = arguments
                    .iter()
                    .any(|argument| argument == "--show-settings");
                if should_show || app.get_webview_window("settings").is_some() {
                    tray::show_settings(app);
                }
            },
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .manage(controller.clone())
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::update_settings,
            commands::inspect_filename_template,
            commands::get_app_info,
            commands::get_app_state,
            commands::get_model_status,
            commands::list_models,
            commands::download_model,
            commands::cancel_model_download,
            commands::delete_model,
            commands::select_target_folder,
            commands::start_recording,
            commands::stop_recording,
            commands::acknowledge_error,
            commands::resolve_recovery,
            commands::open_about_link,
        ])
        .setup(move |app| {
            let show_window = !controller.setup_complete()
                || controller
                    .snapshot()
                    .is_ok_and(|state| state.state == app_state::AppState::RecoveryPending)
                || std::env::args().any(|argument| argument == "--show-settings");
            let window =
                WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
                    .title("masami")
                    .inner_size(560.0, 600.0)
                    .min_inner_size(420.0, 420.0)
                    .resizable(true)
                    .visible(show_window)
                    .devtools(cfg!(debug_assertions))
                    .build()
                    .map_err(|_| AppError::new("settingsWindowUnavailable"))?;
            let close_app = window.app_handle().clone();
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    if let Some(window) = close_app.get_webview_window("settings") {
                        let _ = window.hide();
                    }
                }
            });
            let snapshot = controller.snapshot()?;
            if let Err(error) = tray::create(app.handle(), &snapshot) {
                tracing::warn!(code = error.code);
                let _ = window.show();
            }
            if show_window {
                let _ = window.set_focus();
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|_| AppError::new("applicationRunFailed"))?;
    drop(log_guard);
    Ok(())
}

fn configure_logging(
    data_dir: &std::path::Path,
) -> AppResult<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::{fmt, prelude::*};
    let logs = data_dir.join("logs");
    std::fs::create_dir_all(&logs).map_err(|_| AppError::new("logDirectoryUnavailable"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| AppError::new("logDirectoryUnavailable"))?;
    }
    cleanup_logs(&logs)?;
    let writer = tracing_appender::rolling::daily(&logs, "masami.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(writer);
    tracing_subscriber::registry()
        .with(
            fmt::layer()
                .json()
                .with_ansi(false)
                .with_writer(non_blocking),
        )
        .try_init()
        .map_err(|_| AppError::new("loggingUnavailable"))?;
    Ok(guard)
}

fn cleanup_logs(directory: &std::path::Path) -> AppResult<()> {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(30 * 24 * 60 * 60))
        .ok_or_else(|| AppError::new("logCleanupFailed"))?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(|_| AppError::new("logCleanupFailed"))? {
        let entry = entry.map_err(|_| AppError::new("logCleanupFailed"))?;
        let metadata = entry
            .metadata()
            .map_err(|_| AppError::new("logCleanupFailed"))?;
        if metadata.is_file() {
            if metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH) < cutoff {
                std::fs::remove_file(entry.path())
                    .map_err(|_| AppError::new("logCleanupFailed"))?;
            } else {
                entries.push((
                    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    metadata.len(),
                    entry.path(),
                ));
            }
        }
    }
    let mut total: u64 = entries.iter().map(|entry| entry.1).sum();
    entries.sort_by_key(|entry| entry.0);
    for (_, size, path) in entries {
        if total <= 10 * 1024 * 1024 {
            break;
        }
        std::fs::remove_file(path).map_err(|_| AppError::new("logCleanupFailed"))?;
        total = total.saturating_sub(size);
    }
    Ok(())
}
