use crate::error::AppError;
use crate::settings::Settings;
use serde::Serialize;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppState {
    Idle,
    Starting,
    Recording,
    Stopping,
    PreparingModel,
    Processing,
    RecoveryPending,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IconColor {
    Blue,
    Red,
    Yellow,
    Violet,
}

pub fn icon_color(state: AppState) -> IconColor {
    match state {
        AppState::Recording => IconColor::Red,
        AppState::Stopping | AppState::PreparingModel | AppState::Processing => IconColor::Yellow,
        AppState::Starting => IconColor::Violet,
        AppState::Idle | AppState::RecoveryPending | AppState::Error => IconColor::Blue,
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readiness {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_tab: Option<String>,
}

impl Readiness {
    pub fn ready() -> Self {
        Self {
            kind: "ready".into(),
            reason: None,
            settings_tab: None,
        }
    }

    pub fn blocked(reason: impl Into<String>, tab: Option<&str>) -> Self {
        Self {
            kind: "blocked".into(),
            reason: Some(reason.into()),
            settings_tab: tab.map(ToOwned::to_owned),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AudioOutcome {
    NotRequested,
    Saved,
    Failed { error: AppError },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum JobOutcome {
    Saved {
        #[serde(rename = "transcriptDisplayPath")]
        transcript_display_path: String,
        #[serde(rename = "audioDisplayPath", skip_serializing_if = "Option::is_none")]
        audio_display_path: Option<String>,
        audio: AudioOutcome,
    },
    NoSpeech,
    Failed {
        error: AppError,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastOutcome {
    pub job_id: Uuid,
    pub outcome: JobOutcome,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySummary {
    pub job_id: Uuid,
    pub started_at: String,
    pub duration_ms: u64,
    pub recognition_language: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub app_revision: u64,
    pub state: AppState,
    pub active_job_id: Option<Uuid>,
    pub readiness: Readiness,
    pub last_outcome: Option<LastOutcome>,
    pub pending_recovery: Option<RecoverySummary>,
    pub setup_complete: bool,
    pub microphone_active: bool,
    pub last_error: Option<AppError>,
    pub status_notice: Option<String>,
    pub effective_target_folder: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RecordingMetadata {
    pub job_id: Uuid,
    pub started_at: String,
    pub recognition_language: String,
    pub settings: Settings,
    pub target_directory: PathBuf,
    pub target_directory_identity: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_derived_from_state() {
        assert_eq!(icon_color(AppState::Recording), IconColor::Red);
        assert_eq!(icon_color(AppState::Starting), IconColor::Violet);
        assert_eq!(icon_color(AppState::Processing), IconColor::Yellow);
        assert_eq!(icon_color(AppState::Error), IconColor::Blue);
    }
}
