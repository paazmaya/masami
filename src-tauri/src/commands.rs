use crate::controller::Controller;
use crate::error::{AppError, AppResult};
use crate::filenames;
use crate::settings::{SettingsChange, SettingsPatch, SettingsSnapshot};
use crate::transcription::models::ModelsSnapshot;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime, State};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    name: String,
    version: String,
    description: String,
    tiny_asr_revision: String,
    tiny_asr_license: String,
    links: Vec<AppInfoLink>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfoLink {
    id: String,
    label: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatusSnapshot {
    models_revision: u64,
    pack: crate::transcription::models::ModelPack,
}

#[tauri::command]
pub fn get_settings(controller: State<'_, Arc<Controller>>) -> AppResult<SettingsSnapshot> {
    controller.settings_store().snapshot()
}

#[tauri::command]
pub fn update_settings<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
    patch: SettingsPatch,
) -> AppResult<SettingsChange> {
    let change = controller.update_settings(patch)?;
    app.emit("settings-changed", &change)
        .map_err(|_| AppError::new("internalError"))?;
    controller.refresh_ui(app)?;
    Ok(change)
}

#[tauri::command]
pub fn inspect_filename_template(
    controller: State<'_, Arc<Controller>>,
    template: String,
    caret_utf16: usize,
) -> AppResult<filenames::TemplateInspection> {
    let settings = controller.settings_store().current()?;
    let data = filenames::RecordingNameData {
        job_id: Uuid::parse_str("3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34")
            .map_err(|_| AppError::new("internalError"))?,
        started_at: filenames::parse_recording_time("2026-12-31T14:30:25+02:00")?,
        language: settings.recognition_language.unwrap_or_else(|| "en".into()),
    };
    filenames::inspect(&template, caret_utf16, &data)
}

#[tauri::command]
pub fn get_app_info() -> AppInfo {
    AppInfo {
        name: "masami".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        description: "Private, local speech-to-text for your desktop.".into(),
        tiny_asr_revision: crate::transcription::models::TINYASR_RUNTIME_REVISION.into(),
        tiny_asr_license: "Apache-2.0".into(),
        links: vec![
            AppInfoLink {
                id: "project".into(),
                label: "Project repository".into(),
            },
            AppInfoLink {
                id: "tinyasr".into(),
                label: "TinyASR repository".into(),
            },
            AppInfoLink {
                id: "models".into(),
                label: "TinyASR model repository".into(),
            },
        ],
    }
}

#[tauri::command]
pub fn get_app_state(
    controller: State<'_, Arc<Controller>>,
) -> AppResult<crate::app_state::AppSnapshot> {
    controller.snapshot()
}

#[tauri::command]
pub fn list_models(controller: State<'_, Arc<Controller>>) -> AppResult<ModelsSnapshot> {
    controller.model_snapshot()
}

#[tauri::command]
pub fn get_model_status(
    controller: State<'_, Arc<Controller>>,
    pack_id: String,
) -> AppResult<ModelStatusSnapshot> {
    let snapshot = controller.model_snapshot()?;
    let pack = snapshot
        .packs
        .into_iter()
        .find(|pack| pack.pack_id == pack_id)
        .ok_or_else(|| AppError::new("modelNotFound"))?;
    Ok(ModelStatusSnapshot {
        models_revision: snapshot.models_revision,
        pack,
    })
}

#[tauri::command]
pub async fn download_model<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
    pack_id: String,
) -> AppResult<()> {
    controller
        .inner()
        .clone()
        .download_model(app, pack_id)
        .await
}

#[tauri::command]
pub fn cancel_model_download(
    controller: State<'_, Arc<Controller>>,
    pack_id: String,
    download_id: Uuid,
) -> AppResult<()> {
    controller.cancel_download(&pack_id, download_id)
}

#[tauri::command]
pub fn delete_model<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
    pack_id: String,
) -> AppResult<()> {
    controller.delete_model(&app, &pack_id)
}

#[tauri::command]
pub async fn select_target_folder<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
) -> AppResult<()> {
    let change = controller
        .inner()
        .clone()
        .choose_target(app.clone())
        .await?;
    app.emit("settings-changed", &change)
        .map_err(|_| AppError::new("internalError"))?;
    Ok(())
}

#[tauri::command]
pub async fn start_recording<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
) -> AppResult<()> {
    controller.inner().clone().start_recording(app).await
}

#[tauri::command]
pub async fn stop_recording<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
) -> AppResult<()> {
    controller.inner().clone().stop_recording(app).await
}

#[tauri::command]
pub fn acknowledge_error<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
) -> AppResult<()> {
    controller.acknowledge_error()?;
    crate::tray::update_menu(
        &app,
        &controller.snapshot()?,
        controller.settings_store().current()?.app_language,
    )
}

#[tauri::command]
pub async fn resolve_recovery<R: Runtime>(
    app: AppHandle<R>,
    controller: State<'_, Arc<Controller>>,
    job_id: Uuid,
    action: String,
) -> AppResult<()> {
    controller
        .inner()
        .clone()
        .resolve_recovery(app, job_id, &action)
        .await
}

#[tauri::command]
pub fn open_about_link<R: Runtime>(app: AppHandle<R>, link_id: String) -> AppResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let url = match link_id.as_str() {
        "project" => "https://github.com/paazmaya/masami",
        "tinyasr" => "https://github.com/dkaraush/tinyasr",
        "models" => "https://huggingface.co/TelegramMessenger/TinyASR",
        _ => return Err(AppError::new("linkNotFound")),
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| AppError::new("linkOpenFailed"))
}
