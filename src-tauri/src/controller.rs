use crate::app_state::{
    AppSnapshot, AppState, AudioOutcome, JobOutcome, LastOutcome, Readiness, RecordingMetadata,
};
use crate::audio::capture::CaptureHandle;
use crate::error::{AppError, AppResult};
use crate::filenames::{self, RecordingNameData};
use crate::recovery::{
    PublicationEntry, RecoveryJournal, RecoveryJournalInput, RecoveryStore, create_journal,
};
use crate::settings::{
    SettingsChange, SettingsPatch, SettingsStore, TranscriptionFormat, path_to_persisted,
    persisted_path,
};
use crate::setup::SetupState;
use crate::storage::{TrustedDirectory, effective_target};
use crate::transcription::engine::TranscriptionEngine;
use crate::transcription::models::{ModelManager, ModelsSnapshot, PackCatalog};
use jiff::Zoned;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Runtime};
use uuid::Uuid;

const SHUTDOWN_BUDGET_SECONDS: u64 = 30;

pub struct Controller {
    settings: Arc<SettingsStore>,
    models: Arc<ModelManager>,
    engine: Arc<dyn TranscriptionEngine>,
    recovery: Arc<RecoveryStore>,
    setup: SetupState,
    documents: std::path::PathBuf,
    runtime: Mutex<RuntimeState>,
}

struct RuntimeState {
    revision: u64,
    state: AppState,
    active_job: Option<ActiveJob>,
    last_outcome: Option<LastOutcome>,
    last_error: Option<AppError>,
    pending: Option<RecoveryJournal>,
    startup_notice: Option<String>,
    shutdown_requested: bool,
}

struct ActiveJob {
    metadata: RecordingMetadata,
    pack: PackCatalog,
    wav_path: std::path::PathBuf,
    capture: Option<CaptureHandle>,
}

pub struct ControllerInit {
    pub settings: Arc<SettingsStore>,
    pub models: Arc<ModelManager>,
    pub engine: Arc<dyn TranscriptionEngine>,
    pub recovery: Arc<RecoveryStore>,
    pub setup: SetupState,
    pub documents: std::path::PathBuf,
}

impl Controller {
    pub fn new(init: ControllerInit) -> AppResult<Arc<Self>> {
        let (pending, state, startup_notice) = match init.recovery.load() {
            Ok(Some(journal)) => {
                let warning = journal.capture_warning.clone();
                (Some(journal), AppState::RecoveryPending, warning)
            }
            Ok(None) => (None, AppState::Idle, None),
            Err(error) => (
                None,
                AppState::Error,
                Some(format!(
                    "{}: {}",
                    error.code, "recovery record needs attention"
                )),
            ),
        };
        let removed = init.recovery.cleanup_orphan_spools().unwrap_or_default();
        let notice = if removed.is_empty() {
            startup_notice
        } else {
            Some("orphanRecordingCleanedUp".into())
        };
        Ok(Arc::new(Self {
            settings: init.settings,
            models: init.models,
            engine: init.engine,
            recovery: init.recovery,
            setup: init.setup,
            documents: init.documents,
            runtime: Mutex::new(RuntimeState {
                revision: 0,
                state,
                active_job: None,
                last_outcome: None,
                last_error: notice.as_ref().map(|_| AppError::new("recoveryAttention")),
                startup_notice: notice,
                shutdown_requested: false,
                pending,
            }),
        }))
    }

    pub fn settings_store(&self) -> &SettingsStore {
        &self.settings
    }

    pub fn model_snapshot(&self) -> AppResult<ModelsSnapshot> {
        self.models.snapshot()
    }

    pub fn setup_complete(&self) -> bool {
        self.setup.complete()
    }

    pub fn snapshot(&self) -> AppResult<AppSnapshot> {
        let settings = self.settings.current()?;
        let runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let target = effective_target(settings.target_folder.as_deref(), &self.documents)?;
        let readiness = if runtime.pending.is_some() {
            Readiness::blocked("recoveryPending", Some("speech"))
        } else if settings.recognition_language.is_none() {
            Readiness::blocked("recognitionLanguageMissing", Some("speech"))
        } else if settings
            .recognition_language
            .as_deref()
            .is_some_and(|id| !self.models.available_language(id))
        {
            Readiness::blocked("modelUnavailable", Some("speech"))
        } else {
            match TrustedDirectory::open(&target) {
                Ok(_) => Readiness::ready(),
                Err(_) => Readiness::blocked("destinationUnavailable", Some("configuration")),
            }
        };
        Ok(AppSnapshot {
            app_revision: runtime.revision,
            state: runtime.state,
            active_job_id: runtime.active_job.as_ref().map(|job| job.metadata.job_id),
            readiness,
            last_outcome: runtime.last_outcome.clone(),
            pending_recovery: runtime.pending.as_ref().map(RecoveryStore::summary),
            setup_complete: self.setup.complete(),
            microphone_active: runtime.state == AppState::Recording,
            last_error: runtime.last_error.clone(),
            status_notice: runtime.startup_notice.clone(),
            effective_target_folder: path_to_persisted(&target).ok(),
        })
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> AppResult<SettingsChange> {
        if matches!(patch, SettingsPatch::RecognitionLanguage(_)) {
            let language = match &patch {
                SettingsPatch::RecognitionLanguage(language) => language,
                _ => unreachable!(),
            };
            if !self.models.available_language(language) {
                return Err(AppError::with_context(
                    "recognitionLanguageUnavailable",
                    [("languageId".into(), language.clone())],
                ));
            }
        }
        let change = self.settings.update(patch)?;
        if matches!(
            change.change,
            crate::settings::SettingsPatchDto::RecognitionLanguage(_)
        ) && self.models.snapshot().is_ok()
        {
            self.setup.mark_complete()?;
        }
        self.bump_state_revision()?;
        Ok(change)
    }

    pub fn refresh_ui<R: Runtime>(&self, app: AppHandle<R>) -> AppResult<()> {
        self.notify(app)
    }

    pub fn acknowledge_error(&self) -> AppResult<()> {
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        if runtime.active_job.is_none() {
            runtime.state = if runtime.pending.is_some() {
                AppState::RecoveryPending
            } else {
                AppState::Idle
            };
            runtime.last_error = None;
            runtime.revision += 1;
        }
        Ok(())
    }

    pub async fn start_recording<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>) -> AppResult<()> {
        let settings = self.settings.current()?;
        let language = settings
            .recognition_language
            .clone()
            .ok_or_else(|| AppError::new("recognitionLanguageMissing"))?;
        let pack = self
            .models
            .catalog_for_language(&language)
            .ok_or_else(|| AppError::new("modelUnavailable"))?;
        let target = effective_target(settings.target_folder.as_deref(), &self.documents)?;
        let directory = TrustedDirectory::open(&target)?;
        directory.verify_publication_guarantees()?;
        let _ = directory.path();
        {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            if runtime.state != AppState::Idle || runtime.pending.is_some() {
                return Err(AppError::new("recordingStateUnavailable"));
            }
            runtime.state = AppState::PreparingModel;
            runtime.last_error = None;
            runtime.revision += 1;
        }
        self.notify(app.clone())?;
        let engine = self.engine.clone();
        let model_for_prepare = pack.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || engine.prepare(&model_for_prepare))
            .await
            .map_err(|_| AppError::new("modelWorkerFailed"))?
        {
            self.fail_live(error, &app)?;
            return Err(self
                .last_error()
                .unwrap_or_else(|| AppError::new("modelLoadFailed")));
        }
        if self.shutdown_requested() {
            self.return_to_idle()?;
            return Err(AppError::new("shutdownRequested"));
        }
        self.models.acquire(&pack.pack_id)?;
        {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime.state = AppState::Starting;
            runtime.revision += 1;
        }
        self.notify(app.clone())?;

        let now = Zoned::now();
        let job_id = Uuid::new_v4();
        let wav_path = self.recovery.wav_path(job_id);
        let capture = tokio::task::spawn_blocking(move || CaptureHandle::start(wav_path.clone()))
            .await
            .map_err(|_| AppError::new("audioWorkerFailed"))?;
        let capture = match capture {
            Ok(capture) => capture,
            Err(error) => {
                let _ = self.models.release(&pack.pack_id);
                self.fail_live(error, &app)?;
                return Err(AppError::new("microphoneStartFailed"));
            }
        };
        if self.shutdown_requested() {
            let _ = tokio::task::spawn_blocking(move || capture.stop()).await;
            let _ = self.models.release(&pack.pack_id);
            let _ = std::fs::remove_file(self.recovery.wav_path(job_id));
            self.return_to_idle()?;
            return Err(AppError::new("shutdownRequested"));
        }
        let metadata = RecordingMetadata {
            job_id,
            started_at: now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            recognition_language: language,
            settings,
            target_directory: target,
            target_directory_identity: directory.identity().to_owned(),
        };
        let active = ActiveJob {
            metadata,
            pack,
            wav_path: self.recovery.wav_path(job_id),
            capture: Some(capture),
        };
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        runtime.active_job = Some(active);
        runtime.state = AppState::Recording;
        runtime.revision += 1;
        drop(runtime);
        self.notify(app.clone())?;
        self.spawn_capture_monitor(app);
        Ok(())
    }

    pub async fn stop_recording<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>) -> AppResult<()> {
        let mut active = {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            if runtime.state != AppState::Recording {
                return Err(AppError::new("recordingStateUnavailable"));
            }
            runtime.state = AppState::Stopping;
            runtime.revision += 1;
            runtime
                .active_job
                .take()
                .ok_or_else(|| AppError::new("recordingStateUnavailable"))?
        };
        self.notify(app.clone())?;
        let capture = active
            .capture
            .take()
            .ok_or_else(|| AppError::new("captureUnavailable"))?;
        let capture_result = tokio::task::spawn_blocking(move || capture.stop())
            .await
            .map_err(|_| AppError::new("audioWorkerFailed"))?;
        let stats = match capture_result {
            Ok(stats) => stats,
            Err(error) => {
                let _ = self.models.release(&active.pack.pack_id);
                let _ = std::fs::remove_file(&active.wav_path);
                self.fail_live(error, &app)?;
                return Err(AppError::new("privateAudioFinaliseFailed"));
            }
        };
        {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime.startup_notice = if stats.duration_cap_reached {
                Some("recordingStoppedAtDurationCap".into())
            } else if stats.callback_error.is_some() {
                Some("recordingIncompleteDeviceLoss".into())
            } else {
                None
            };
        }
        let capture_warning = if stats.duration_cap_reached {
            Some("recordingStoppedAtDurationCap".to_owned())
        } else if stats.callback_error.is_some() {
            Some("recordingIncompleteDeviceLoss".to_owned())
        } else {
            None
        };
        if stats.duration_ms == 0 {
            let _ = self.models.release(&active.pack.pack_id);
            let _ = std::fs::remove_file(&active.wav_path);
            self.fail_live(AppError::new("noUsableAudioCaptured"), &app)?;
            return Err(AppError::new("noUsableAudioCaptured"));
        }
        let journal_result = (|| -> AppResult<RecoveryJournal> {
            let identity = std::fs::metadata(&active.wav_path)
                .map(|metadata| {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        return format!("unix:{}:{}", metadata.dev(), metadata.ino());
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        return format!(
                            "windows:{}:{}",
                            metadata.volume_serial_number().unwrap_or(0),
                            metadata.file_index().unwrap_or(0)
                        );
                    }
                    #[allow(unreachable_code)]
                    String::new()
                })
                .map_err(|_| AppError::new("privateAudioFinaliseFailed"))?;
            let journal = create_journal(RecoveryJournalInput {
                job_id: active.metadata.job_id,
                started_at: &active.metadata.started_at,
                duration_ms: stats.duration_ms,
                recognition_language: &active.metadata.recognition_language,
                model_pack: &active.pack.pack_id,
                model_revision: &active.pack.revision,
                wav_identity: &identity,
                target_directory: &active.metadata.target_directory,
                directory_identity: &active.metadata.target_directory_identity,
                settings: &active.metadata.settings,
                capture_warning,
            })?;
            self.recovery.save(&journal)?;
            Ok(journal)
        })();
        let journal = match journal_result {
            Ok(journal) => journal,
            Err(error) => {
                let _ = self.models.release(&active.pack.pack_id);
                let _ = std::fs::remove_file(&active.wav_path);
                self.fail_live(error, &app)?;
                return Err(AppError::new("privateAudioFinaliseFailed"));
            }
        };
        {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime.pending = Some(journal.clone());
            runtime.active_job = None;
            runtime.state = AppState::Processing;
            runtime.revision += 1;
        }
        self.notify(app.clone())?;
        match self
            .process_journal(journal.clone(), false, app.clone())
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => {
                self.process_failure(error, active.pack.pack_id.clone(), false, app)
                    .await
            }
        }
    }

    pub async fn resolve_recovery<R: Runtime>(
        self: &Arc<Self>,
        app: AppHandle<R>,
        job_id: Uuid,
        action: &str,
    ) -> AppResult<()> {
        let journal = {
            let runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime
                .pending
                .clone()
                .ok_or_else(|| AppError::new("recoveryNotFound"))?
        };
        if journal.job_id != job_id {
            return Err(AppError::new("recoveryNotFound"));
        }
        match action {
            "later" => Ok(()),
            "discard" => {
                self.recovery.discard(job_id)?;
                let mut runtime = self
                    .runtime
                    .lock()
                    .map_err(|_| AppError::new("internalError"))?;
                runtime.pending = None;
                runtime.last_error = None;
                runtime.state = AppState::Idle;
                runtime.revision += 1;
                drop(runtime);
                self.notify(app)
            }
            "restart" => {
                let pack = self
                    .models
                    .pack(&journal.model.pack_id)
                    .map_err(|_| AppError::new("recoveryModelUnavailable"))?;
                if !self
                    .models
                    .catalog_for_language(&journal.recognition_language)
                    .is_some_and(|available| available.pack_id == pack.pack_id)
                {
                    return Err(AppError::new("recoveryModelUnavailable"));
                }
                self.models.acquire(&pack.pack_id)?;
                {
                    let mut runtime = self
                        .runtime
                        .lock()
                        .map_err(|_| AppError::new("internalError"))?;
                    runtime.state = AppState::PreparingModel;
                    runtime.last_error = None;
                    runtime.revision += 1;
                }
                self.notify(app.clone())?;
                let engine = self.engine.clone();
                let model = pack.clone();
                let prepared = tokio::task::spawn_blocking(move || engine.prepare(&model))
                    .await
                    .map_err(|_| AppError::new("modelWorkerFailed"))?;
                if let Err(error) = prepared {
                    let _ = self.models.release(&pack.pack_id);
                    self.recovery_failure(error, app)?;
                    return Ok(());
                }
                {
                    let mut runtime = self
                        .runtime
                        .lock()
                        .map_err(|_| AppError::new("internalError"))?;
                    runtime.state = AppState::Processing;
                    runtime.revision += 1;
                }
                self.notify(app.clone())?;
                let result = self
                    .process_journal(journal.clone(), true, app.clone())
                    .await;
                if let Err(error) = result {
                    self.process_failure(error, pack.pack_id, true, app).await
                } else {
                    Ok(())
                }
            }
            _ => Err(AppError::new("invalidRecoveryAction")),
        }
    }

    pub async fn download_model<R: Runtime>(
        self: &Arc<Self>,
        app: AppHandle<R>,
        pack_id: String,
    ) -> AppResult<()> {
        let (pack, download_id, cancelled) = self.models.begin_download(&pack_id)?;
        self.models_changed(&app)?;
        let models = self.models.clone();
        let download_app = app.clone();
        let result = tokio::spawn(async move {
            models
                .download(&download_app, pack.clone(), download_id, cancelled)
                .await
        })
        .await
        .map_err(|_| AppError::new("modelWorkerFailed"))?;
        self.models
            .finish_download(&pack_id, download_id, result.as_ref().err().cloned())?;
        self.models_changed(&app)?;
        if result.is_ok() {
            let _ = self.bump_state_revision();
            self.notify(app)?;
        }
        result
    }

    pub fn cancel_download(&self, pack_id: &str, download_id: Uuid) -> AppResult<()> {
        self.models.cancel(pack_id, download_id)
    }

    pub fn delete_model<R: Runtime>(&self, app: &AppHandle<R>, pack_id: &str) -> AppResult<()> {
        self.models.delete(pack_id)?;
        self.models_changed(app)?;
        let _ = self.bump_state_revision();
        self.notify(app.clone())
    }

    pub async fn choose_target<R: Runtime>(&self, app: AppHandle<R>) -> AppResult<SettingsChange> {
        use tauri_plugin_dialog::DialogExt;
        let selected = app
            .dialog()
            .file()
            .set_title("Choose transcription folder")
            .blocking_pick_folder()
            .ok_or_else(|| AppError::new("folderSelectionCancelled"))?;
        let selected = selected
            .into_path()
            .map_err(|_| AppError::new("folderSelectionInvalid"))?;
        path_to_persisted(&selected)?;
        TrustedDirectory::open(&selected)?.verify_publication_guarantees()?;
        let change = self.settings.set_target_folder(&selected)?;
        self.bump_state_revision()?;
        self.notify(app)?;
        Ok(change)
    }

    pub async fn graceful_quit<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>) {
        if let Ok(mut runtime) = self.runtime.lock() {
            runtime.shutdown_requested = true;
        }
        self.models.cancel_all();
        if self
            .snapshot()
            .is_ok_and(|snapshot| snapshot.state == AppState::Recording)
        {
            let controller = self.clone();
            let quit_app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = controller.stop_recording(quit_app).await;
            });
        }
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(SHUTDOWN_BUDGET_SECONDS),
            async {
                loop {
                    if self.snapshot().is_ok_and(|snapshot| {
                        (snapshot.state == AppState::Idle && !self.models.downloads_active())
                            || snapshot.state == AppState::RecoveryPending
                            || snapshot.state == AppState::Error
                    }) {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            },
        )
        .await;
        app.exit(0);
    }

    fn shutdown_requested(&self) -> bool {
        self.runtime
            .lock()
            .is_ok_and(|runtime| runtime.shutdown_requested)
    }

    fn return_to_idle(&self) -> AppResult<()> {
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        runtime.active_job = None;
        runtime.state = AppState::Idle;
        runtime.revision += 1;
        Ok(())
    }

    fn spawn_capture_monitor<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>) {
        let controller = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                let (recording, needs_stop) = match controller.runtime.lock() {
                    Ok(runtime) => (
                        runtime.state == AppState::Recording,
                        runtime
                            .active_job
                            .as_ref()
                            .and_then(|job| job.capture.as_ref())
                            .is_some_and(CaptureHandle::needs_stop),
                    ),
                    Err(_) => break,
                };
                if !recording {
                    break;
                }
                if needs_stop {
                    let _ = controller.clone().stop_recording(app).await;
                    break;
                }
            }
        });
    }

    async fn process_journal<R: Runtime>(
        self: &Arc<Self>,
        mut journal: RecoveryJournal,
        resumed: bool,
        app: AppHandle<R>,
    ) -> AppResult<()> {
        let pack = self.models.pack(&journal.model.pack_id)?;
        let target_text = journal.output.target_directory.clone();
        let target = persisted_path(&target_text);
        let directory = TrustedDirectory::open(&target).map_err(|error| {
            AppError::with_context(
                "recoveryDestinationUnavailable",
                [("cause".into(), error.code)],
            )
        })?;
        directory.verify_publication_guarantees()?;
        if directory.identity() != journal.output.directory_identity {
            let error = AppError::new("recoveryDestinationChanged");
            return self
                .process_failure(error, journal.model.pack_id, resumed, app)
                .await;
        }

        let published = if let Some(publication) = &journal.publication.transcript {
            if publication.state == "published" {
                if let Some(identity) = &publication.published_identity {
                    if !directory.reconcile(&publication.candidate_name, identity)? {
                        let error = AppError::new("recoveryOutputMissing");
                        return self
                            .process_failure(error, pack.pack_id.clone(), resumed, app)
                            .await;
                    }
                    true
                } else {
                    let error = AppError::new("recoveryPublicationUncertain");
                    return self
                        .process_failure(error, pack.pack_id.clone(), resumed, app)
                        .await;
                }
            } else if publication.state == "publishing" {
                let error = AppError::new("recoveryPublicationUncertain");
                return self
                    .process_failure(error, pack.pack_id.clone(), resumed, app)
                    .await;
            } else {
                false
            }
        } else {
            false
        };

        let mut transcript_name = journal
            .publication
            .transcript
            .as_ref()
            .map(|entry| entry.candidate_name.clone());
        let mut transcript_display_path = None;
        if !published {
            let wav_path = self.recovery.wav_path(journal.job_id);
            let engine = self.engine.clone();
            let language = journal.recognition_language.clone();
            let model = pack.clone();
            let wav_for_engine = wav_path.clone();
            let text = tokio::task::spawn_blocking(move || {
                engine.transcribe(&wav_for_engine, &model, &language)
            })
            .await
            .map_err(|_| AppError::new("transcriptionWorkerFailed"))?;
            let text = match text {
                Ok(text) => text,
                Err(error) => {
                    return self
                        .process_failure(error, pack.pack_id, resumed, app)
                        .await;
                }
            };
            let Some(text) = text else {
                let outcome = JobOutcome::NoSpeech;
                return self
                    .settle_success(journal, outcome, pack.pack_id, app)
                    .await;
            };
            let started_at = filenames::parse_recording_time(&journal.started_at)
                .map_err(|_| AppError::new("recoveryMetadataInvalid"))?;
            let name_data = RecordingNameData {
                job_id: journal.job_id,
                started_at: started_at.clone(),
                language: journal.recognition_language.clone(),
            };
            let base = filenames::render(&journal.output.filename_template, &name_data)?;
            let extension = match journal.output.transcription_format {
                TranscriptionFormat::Txt => "txt",
                TranscriptionFormat::Md => "md",
            };
            let content = match journal.output.transcription_format {
                TranscriptionFormat::Txt => text,
                TranscriptionFormat::Md => format!(
                    "---\ndate: {}\ndurationMs: {}\nlanguage: {}\n---\n\n{}\n",
                    started_at.strftime("%Y-%m-%dT%H:%M:%S%:z"),
                    journal.duration_ms,
                    journal.recognition_language,
                    text
                ),
            };
            let candidate_base =
                directory.available_base(&base, extension, journal.output.save_audio)?;
            let candidate = format!("{candidate_base}.{extension}");
            let staged = directory.stage_bytes(content.as_bytes())?;
            journal.publication.transcript = Some(PublicationEntry {
                state: "publishing".into(),
                candidate_name: candidate.clone(),
                staged_file_identity: Some(staged.identity.clone()),
                published_identity: None,
            });
            self.recovery.save(&journal)?;
            let published_file = match directory.publish_staged(&staged, &candidate) {
                Ok(file) => file,
                Err(error) if error.code == "outputNameOccupied" => {
                    let retry_base =
                        directory.available_base(&base, extension, journal.output.save_audio)?;
                    let retry = format!("{retry_base}.{extension}");
                    let retry_staged = directory.stage_bytes(content.as_bytes())?;
                    journal.publication.transcript = Some(PublicationEntry {
                        state: "publishing".into(),
                        candidate_name: retry.clone(),
                        staged_file_identity: Some(retry_staged.identity.clone()),
                        published_identity: None,
                    });
                    self.recovery.save(&journal)?;
                    directory.publish_staged(&retry_staged, &retry)?
                }
                Err(error) => {
                    return self
                        .process_failure(error, pack.pack_id, resumed, app)
                        .await;
                }
            };
            journal.publication.transcript = Some(PublicationEntry {
                state: "published".into(),
                candidate_name: published_file.candidate_name.clone(),
                staged_file_identity: journal
                    .publication
                    .transcript
                    .as_ref()
                    .and_then(|entry| entry.staged_file_identity.clone()),
                published_identity: Some(published_file.identity),
            });
            self.recovery.save(&journal)?;
            transcript_name = Some(published_file.candidate_name);
            transcript_display_path = Some(published_file.display_path);
        } else if let Some(name) = &transcript_name {
            transcript_display_path =
                Some(directory.path().join(name).to_string_lossy().into_owned());
        }

        let mut audio_outcome = AudioOutcome::NotRequested;
        let mut audio_display_path = None;
        if journal.output.save_audio {
            let base = transcript_name
                .as_deref()
                .and_then(|name| name.rsplit_once('.').map(|(base, _)| base))
                .ok_or_else(|| AppError::new("publicationStateInvalid"))?
                .to_owned();
            let audio_name = format!("{base}.wav");
            if let Some(publication) = &journal.publication.audio {
                if publication.state == "published" {
                    let identity = publication
                        .published_identity
                        .as_deref()
                        .ok_or_else(|| AppError::new("recoveryPublicationUncertain"))?;
                    if !directory.reconcile(&publication.candidate_name, identity)? {
                        let error = AppError::new("recoveryOutputMissing");
                        return self
                            .process_failure(error, pack.pack_id, resumed, app)
                            .await;
                    }
                    audio_outcome = AudioOutcome::Saved;
                    audio_display_path = Some(
                        directory
                            .path()
                            .join(&publication.candidate_name)
                            .to_string_lossy()
                            .into_owned(),
                    );
                } else if publication.state == "publishing" {
                    let error = AppError::new("recoveryPublicationUncertain");
                    return self
                        .process_failure(error, pack.pack_id, resumed, app)
                        .await;
                }
            }
            if matches!(audio_outcome, AudioOutcome::Saved) {
                return self
                    .settle_success(
                        journal,
                        JobOutcome::Saved {
                            transcript_display_path: transcript_display_path
                                .ok_or_else(|| AppError::new("publicationStateInvalid"))?,
                            audio_display_path,
                            audio: audio_outcome,
                        },
                        pack.pack_id,
                        app,
                    )
                    .await;
            }
            let wav_path = self.recovery.wav_path(journal.job_id);
            let audio_bytes =
                std::fs::read(&wav_path).map_err(|_| AppError::new("privateAudioUnavailable"))?;
            let staged_audio = directory.stage_bytes(&audio_bytes)?;
            journal.publication.audio = Some(PublicationEntry {
                state: "publishing".into(),
                candidate_name: audio_name.clone(),
                staged_file_identity: Some(staged_audio.identity.clone()),
                published_identity: None,
            });
            self.recovery.save(&journal)?;
            match directory.publish_staged(&staged_audio, &audio_name) {
                Ok(audio_file) => {
                    journal.publication.audio = Some(PublicationEntry {
                        state: "published".into(),
                        candidate_name: audio_name,
                        staged_file_identity: Some(staged_audio.identity),
                        published_identity: Some(audio_file.identity),
                    });
                    self.recovery.save(&journal)?;
                    audio_outcome = AudioOutcome::Saved;
                    audio_display_path = Some(audio_file.display_path);
                }
                Err(error) => {
                    audio_outcome = AudioOutcome::Failed { error };
                }
            }
        }
        let outcome = JobOutcome::Saved {
            transcript_display_path: transcript_display_path
                .ok_or_else(|| AppError::new("publicationStateInvalid"))?,
            audio_display_path,
            audio: audio_outcome,
        };
        self.settle_success(journal, outcome, pack.pack_id, app)
            .await
    }

    async fn settle_success<R: Runtime>(
        &self,
        journal: RecoveryJournal,
        outcome: JobOutcome,
        pack_id: String,
        app: AppHandle<R>,
    ) -> AppResult<()> {
        self.recovery.discard(journal.job_id)?;
        let _ = self.models.release(&pack_id);
        {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime.state = AppState::Idle;
            runtime.pending = None;
            runtime.active_job = None;
            runtime.last_error = None;
            runtime.last_outcome = Some(LastOutcome {
                job_id: journal.job_id,
                outcome: outcome.clone(),
            });
            runtime.revision += 1;
        }
        let completed = matches!(outcome, JobOutcome::Saved { .. } | JobOutcome::NoSpeech);
        let payload = serde_json::json!({
            "appRevision": self.snapshot()?.app_revision,
            "jobId": journal.job_id,
            "outcome": outcome
        });
        if completed {
            app.emit("transcription-completed", payload)
                .map_err(|_| AppError::new("internalError"))?;
        }
        let settings = self.settings.current()?;
        if settings.notify_on_completion {
            use tauri_plugin_notification::NotificationExt;
            let _ = app
                .notification()
                .builder()
                .title("masami")
                .body("Transcription completed")
                .show();
        }
        self.notify(app)
    }

    async fn process_failure<R: Runtime>(
        &self,
        error: AppError,
        pack_id: String,
        resumed: bool,
        app: AppHandle<R>,
    ) -> AppResult<()> {
        let _ = self.models.release(&pack_id);
        let failed_job = self
            .runtime
            .lock()
            .ok()
            .and_then(|runtime| runtime.pending.as_ref().map(|job| job.job_id));
        if resumed {
            self.recovery_failure(error.clone(), app)?;
        } else {
            if let Some(pending) = failed_job {
                let _ = self.recovery.discard(pending);
            }
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| AppError::new("internalError"))?;
            runtime.pending = None;
            runtime.last_outcome = failed_job.map(|job_id| LastOutcome {
                job_id,
                outcome: JobOutcome::Failed {
                    error: error.clone(),
                },
            });
            runtime.last_error = Some(error.clone());
            runtime.state = AppState::Error;
            runtime.revision += 1;
            drop(runtime);
            self.notify(app.clone())?;
            let payload = serde_json::json!({
                "appRevision": self.snapshot()?.app_revision,
                "error": error
            });
            app.emit("transcription-failed", payload)
                .map_err(|_| AppError::new("internalError"))?;
        }
        Ok(())
    }

    fn recovery_failure<R: Runtime>(&self, error: AppError, app: AppHandle<R>) -> AppResult<()> {
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        runtime.last_error = Some(error);
        runtime.state = AppState::RecoveryPending;
        runtime.revision += 1;
        drop(runtime);
        self.notify(app)
    }

    fn fail_live<R: Runtime>(&self, error: AppError, app: &AppHandle<R>) -> AppResult<()> {
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        runtime.state = AppState::Error;
        runtime.last_error = Some(error);
        runtime.active_job = None;
        runtime.revision += 1;
        drop(runtime);
        self.notify(app.clone())
    }

    fn last_error(&self) -> Option<AppError> {
        self.runtime
            .lock()
            .ok()
            .and_then(|runtime| runtime.last_error.clone())
    }

    fn bump_state_revision(&self) -> AppResult<()> {
        let mut runtime = self
            .runtime
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        runtime.revision += 1;
        Ok(())
    }

    fn notify<R: Runtime>(&self, app: AppHandle<R>) -> AppResult<()> {
        let snapshot = self.snapshot()?;
        app.emit(
            "app-state-changed",
            serde_json::json!({
                "appRevision": snapshot.app_revision,
                "state": snapshot.state,
                "activeJobId": snapshot.active_job_id
            }),
        )
        .map_err(|_| AppError::new("internalError"))?;
        crate::tray::update_menu(&app, &snapshot, self.settings.current()?.app_language)
    }

    fn models_changed<R: Runtime>(&self, app: &AppHandle<R>) -> AppResult<()> {
        let snapshot = self.models.snapshot()?;
        app.emit(
            "models-changed",
            serde_json::json!({"modelsRevision": snapshot.models_revision}),
        )
        .map_err(|_| AppError::new("internalError"))
    }
}
