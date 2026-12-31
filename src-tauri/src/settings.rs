use crate::error::{AppError, AppResult};
use crate::filenames;
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptionFormat {
    Txt,
    Md,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub transcription_format: TranscriptionFormat,
    pub filename_template: String,
    pub target_folder: Option<String>,
    pub save_audio: bool,
    pub notify_on_completion: bool,
    pub app_language: String,
    pub theme: String,
    pub recognition_language: Option<String>,
    pub show_only_matching_models: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            transcription_format: TranscriptionFormat::Txt,
            filename_template: "{date}_{time}_{language}".into(),
            target_folder: None,
            save_audio: false,
            notify_on_completion: false,
            app_language: "auto".into(),
            theme: "os".into(),
            recognition_language: None,
            show_only_matching_models: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiskSettings {
    schema_version: u16,
    #[serde(flatten)]
    settings: Settings,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "camelCase")]
pub enum SettingsPatch {
    TranscriptionFormat(TranscriptionFormat),
    FilenameTemplate(String),
    RestoreDefaultTarget(bool),
    SaveAudio(bool),
    NotifyOnCompletion(bool),
    AppLanguage(String),
    Theme(String),
    RecognitionLanguage(String),
    ShowOnlyMatchingModels(bool),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChange {
    pub settings_revision: u64,
    pub change: SettingsPatchDto,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "field", content = "value", rename_all = "camelCase")]
pub enum SettingsPatchDto {
    TranscriptionFormat(TranscriptionFormat),
    FilenameTemplate(String),
    RestoreDefaultTarget(bool),
    TargetFolder(String),
    SaveAudio(bool),
    NotifyOnCompletion(bool),
    AppLanguage(String),
    Theme(String),
    RecognitionLanguage(String),
    ShowOnlyMatchingModels(bool),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub settings_revision: u64,
    pub settings: Settings,
    pub notice: Option<String>,
}

#[derive(Debug)]
pub struct SettingsStore {
    config_path: PathBuf,
    state: Mutex<SettingsState>,
}

#[derive(Debug)]
struct SettingsState {
    revision: u64,
    settings: Settings,
    notice: Option<String>,
}

impl SettingsStore {
    pub fn load(config_dir: &Path) -> AppResult<Self> {
        fs::create_dir_all(config_dir).map_err(|_| AppError::new("configurationUnavailable"))?;
        private_directory(config_dir)?;
        let config_path = config_dir.join("settings.json");
        let backup_path = config_dir.join("settings.backup.json");
        let prior_exists = config_path.exists() || backup_path.exists();
        let primary = read_settings(&config_path);
        let (settings, notice) = match primary {
            Ok(settings) => (settings, None),
            Err(primary_error) => match read_settings(&backup_path) {
                Ok(settings) => {
                    write_file_private(&config_path, &serialize_disk(&settings)?)?;
                    (
                        settings,
                        Some("configurationRecoveredFromBackup".to_owned()),
                    )
                }
                Err(_) if prior_exists => {
                    (Settings::default(), Some("configurationReset".to_owned()))
                }
                Err(_) if matches!(primary_error.code.as_str(), "configurationMissing") => {
                    (Settings::default(), None)
                }
                Err(_) => (Settings::default(), Some("configurationReset".to_owned())),
            },
        };
        Ok(Self {
            config_path,
            state: Mutex::new(SettingsState {
                revision: 0,
                settings,
                notice,
            }),
        })
    }

    pub fn snapshot(&self) -> AppResult<SettingsSnapshot> {
        let state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        Ok(SettingsSnapshot {
            settings_revision: state.revision,
            settings: state.settings.clone(),
            notice: state.notice.clone(),
        })
    }

    pub fn update(&self, patch: SettingsPatch) -> AppResult<SettingsChange> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let mut candidate = state.settings.clone();
        let dto = apply_patch(&mut candidate, patch)?;
        filenames::validate(&candidate.filename_template)?;
        validate_values(&candidate)?;
        write_settings(&self.config_path, &candidate)?;
        state.settings = candidate;
        state.revision += 1;
        Ok(SettingsChange {
            settings_revision: state.revision,
            change: dto,
        })
    }

    pub fn current(&self) -> AppResult<Settings> {
        Ok(self.snapshot()?.settings)
    }

    pub fn set_target_folder(&self, path: &Path) -> AppResult<SettingsChange> {
        let persisted = path_to_persisted(path)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let mut candidate = state.settings.clone();
        candidate.target_folder = Some(persisted.clone());
        validate_values(&candidate)?;
        write_settings(&self.config_path, &candidate)?;
        state.settings = candidate;
        state.revision += 1;
        Ok(SettingsChange {
            settings_revision: state.revision,
            change: SettingsPatchDto::TargetFolder(persisted),
        })
    }
}

fn apply_patch(settings: &mut Settings, patch: SettingsPatch) -> AppResult<SettingsPatchDto> {
    let dto = match patch {
        SettingsPatch::TranscriptionFormat(value) => {
            settings.transcription_format = value.clone();
            SettingsPatchDto::TranscriptionFormat(value)
        }
        SettingsPatch::FilenameTemplate(value) => {
            filenames::validate(&value)?;
            settings.filename_template = value.clone();
            SettingsPatchDto::FilenameTemplate(value)
        }
        SettingsPatch::RestoreDefaultTarget(value) => {
            if !value {
                return Err(AppError::new("invalidSettingValue"));
            }
            settings.target_folder = None;
            SettingsPatchDto::RestoreDefaultTarget(true)
        }
        SettingsPatch::SaveAudio(value) => {
            settings.save_audio = value;
            SettingsPatchDto::SaveAudio(value)
        }
        SettingsPatch::NotifyOnCompletion(value) => {
            settings.notify_on_completion = value;
            SettingsPatchDto::NotifyOnCompletion(value)
        }
        SettingsPatch::AppLanguage(value) => {
            settings.app_language = value.clone();
            SettingsPatchDto::AppLanguage(value)
        }
        SettingsPatch::Theme(value) => {
            settings.theme = value.clone();
            SettingsPatchDto::Theme(value)
        }
        SettingsPatch::RecognitionLanguage(value) => {
            settings.recognition_language = Some(value.clone());
            SettingsPatchDto::RecognitionLanguage(value)
        }
        SettingsPatch::ShowOnlyMatchingModels(value) => {
            settings.show_only_matching_models = value;
            SettingsPatchDto::ShowOnlyMatchingModels(value)
        }
    };
    Ok(dto)
}

pub fn path_to_persisted(path: &Path) -> AppResult<String> {
    let text = path
        .to_str()
        .ok_or_else(|| AppError::new("pathNotUnicodeRoundTrip"))?;
    if Path::new(text) != path {
        return Err(AppError::new("pathNotUnicodeRoundTrip"));
    }
    Ok(text.to_owned())
}

pub fn persisted_path(value: &str) -> PathBuf {
    PathBuf::from(value)
}

fn validate_values(settings: &Settings) -> AppResult<()> {
    if !["auto", "en-US", "fi-FI", "fr-FR", "pt-BR"].contains(&settings.app_language.as_str()) {
        return Err(AppError::new("invalidSettingValue"));
    }
    if !["light", "dark", "os"].contains(&settings.theme.as_str()) {
        return Err(AppError::new("invalidSettingValue"));
    }
    Ok(())
}

fn read_settings(path: &Path) -> AppResult<Settings> {
    let bytes = fs::read(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AppError::new("configurationMissing")
        } else {
            AppError::new("configurationUnreadable")
        }
    })?;
    let disk: DiskSettings =
        serde_json::from_slice(&bytes).map_err(|_| AppError::new("configurationInvalid"))?;
    if disk.schema_version > 1 {
        return Err(AppError::new("configurationVersionUnsupported"));
    }
    validate_values(&disk.settings)?;
    filenames::validate(&disk.settings.filename_template)?;
    Ok(disk.settings)
}

fn serialize_disk(settings: &Settings) -> AppResult<Vec<u8>> {
    serde_json::to_vec_pretty(&DiskSettings {
        schema_version: 1,
        settings: settings.clone(),
    })
    .map_err(|_| AppError::new("configurationWriteFailed"))
}

fn write_settings(path: &Path, settings: &Settings) -> AppResult<()> {
    let bytes = serialize_disk(settings)?;
    let backup = path.with_file_name("settings.backup.json");
    if let Ok(previous) = fs::read(path) {
        write_file_private(&backup, &previous)?;
        sync_parent(&backup)?;
    }
    write_file_atomic(path, &bytes)?;
    sync_parent(path)
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::new("configurationWriteFailed"))?;
    fs::create_dir_all(parent).map_err(|_| AppError::new("configurationWriteFailed"))?;
    let temp = parent.join(format!(".settings-{}.tmp", Uuid::new_v4()));
    write_file_private(&temp, bytes)?;
    fs::rename(temp, path).map_err(|_| AppError::new("configurationWriteFailed"))
}

pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    write_file_atomic(path, bytes).and_then(|_| sync_parent(path))
}

fn write_file_private(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| AppError::new("configurationWriteFailed"))?;
    file.write_all(bytes)
        .map_err(|_| AppError::new("configurationWriteFailed"))?;
    file.sync_all()
        .map_err(|_| AppError::new("configurationWriteFailed"))
}

fn sync_parent(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            let directory =
                fs::File::open(parent).map_err(|_| AppError::new("configurationWriteFailed"))?;
            directory
                .sync_all()
                .map_err(|_| AppError::new("configurationWriteFailed"))?;
        }
    }
    Ok(())
}

fn private_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| AppError::new("configurationUnavailable"))?;
    }
    Ok(())
}

#[allow(dead_code)]
fn os_roundtrip(value: &OsStr) -> bool {
    let string: OsString = value.to_owned();
    string == value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_reload() {
        let temp = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(temp.path()).unwrap();
        store.update(SettingsPatch::SaveAudio(true)).expect("save");
        let loaded = SettingsStore::load(temp.path()).unwrap();
        assert!(loaded.current().unwrap().save_audio);
    }

    #[test]
    fn invalid_template_does_not_replace_committed_value() {
        let temp = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(temp.path()).unwrap();
        let original = store.current().unwrap().filename_template;
        assert!(
            store
                .update(SettingsPatch::FilenameTemplate("../bad".into()))
                .is_err()
        );
        assert_eq!(store.current().unwrap().filename_template, original);
    }

    #[test]
    fn recovers_the_last_known_good_backup() {
        let temp = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(temp.path()).unwrap();
        store.update(SettingsPatch::SaveAudio(true)).unwrap();
        store
            .update(SettingsPatch::NotifyOnCompletion(true))
            .unwrap();
        std::fs::write(temp.path().join("settings.json"), b"{invalid").unwrap();
        let recovered = SettingsStore::load(temp.path())
            .unwrap()
            .snapshot()
            .unwrap();
        assert!(recovered.settings.save_audio);
        assert_eq!(
            recovered.notice.as_deref(),
            Some("configurationRecoveredFromBackup")
        );
    }
}
