use crate::app_state::RecoverySummary;
use crate::error::{AppError, AppResult};
use crate::settings::{Settings, TranscriptionFormat, path_to_persisted};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryJournal {
    pub schema_version: u16,
    pub job_id: Uuid,
    pub started_at: String,
    pub duration_ms: u64,
    pub recognition_language: String,
    #[serde(default)]
    pub capture_warning: Option<String>,
    pub model: RecoveryModel,
    pub wav: RecoveryWav,
    pub output: RecoveryOutput,
    pub publication: PublicationJournal,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryModel {
    pub pack_id: String,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryWav {
    pub file_identity: String,
    pub encoding: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryOutput {
    pub target_directory: String,
    pub directory_identity: String,
    pub transcription_format: TranscriptionFormat,
    pub filename_template: String,
    pub save_audio: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationJournal {
    pub transcript: Option<PublicationEntry>,
    pub audio: Option<PublicationEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationEntry {
    pub state: String,
    pub candidate_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged_file_identity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_identity: Option<String>,
}

pub struct RecoveryStore {
    root: PathBuf,
}

impl RecoveryStore {
    pub fn new(data_dir: &Path) -> AppResult<Self> {
        let root = data_dir.join("recovery");
        fs::create_dir_all(&root).map_err(|_| AppError::new("recoveryUnavailable"))?;
        private_directory(&root)?;
        Ok(Self { root })
    }

    pub fn wav_path(&self, job_id: Uuid) -> PathBuf {
        self.root.join(format!("{job_id}.wav"))
    }

    pub fn journal_path(&self) -> PathBuf {
        self.root.join("pending.json")
    }

    pub fn load(&self) -> AppResult<Option<RecoveryJournal>> {
        let journal_path = self.journal_path();
        let bytes = match fs::read(&journal_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(AppError::new("recoveryUnreadable")),
        };
        let journal: RecoveryJournal =
            serde_json::from_slice(&bytes).map_err(|_| AppError::new("recoveryJournalInvalid"))?;
        if journal.schema_version != 1 {
            return Err(AppError::new("recoveryVersionUnsupported"));
        }
        if !journal.wav.encoding.eq_ignore_ascii_case("pcmS16Le")
            || journal.wav.sample_rate_hz != 16_000
            || journal.wav.channels != 1
            || journal.wav.bits_per_sample != 16
        {
            return Err(AppError::new("recoveryWavFormatInvalid"));
        }
        let wav_path = self.wav_path(journal.job_id);
        let metadata = match fs::metadata(&wav_path) {
            Ok(metadata) => metadata,
            Err(_) => return Err(AppError::new("recoveryWavMissing")),
        };
        if metadata.len() <= 44 {
            return Err(AppError::new("recoveryWavIncomplete"));
        }
        Ok(Some(journal))
    }

    pub fn save(&self, journal: &RecoveryJournal) -> AppResult<()> {
        if journal.job_id.to_string().is_empty() {
            return Err(AppError::new("recoveryInvalid"));
        }
        let bytes =
            serde_json::to_vec_pretty(journal).map_err(|_| AppError::new("recoveryWriteFailed"))?;
        write_atomic_private(&self.journal_path(), &bytes)
    }

    pub fn discard(&self, job_id: Uuid) -> AppResult<()> {
        let wav = self.wav_path(job_id);
        if wav.exists() {
            fs::remove_file(wav).map_err(|_| AppError::new("recoveryCleanupFailed"))?;
        }
        let journal = self.journal_path();
        if journal.exists() {
            fs::remove_file(journal).map_err(|_| AppError::new("recoveryCleanupFailed"))?;
        }
        sync_directory(&self.root)
    }

    pub fn summary(journal: &RecoveryJournal) -> RecoverySummary {
        RecoverySummary {
            job_id: journal.job_id,
            started_at: journal.started_at.clone(),
            duration_ms: journal.duration_ms,
            recognition_language: journal.recognition_language.clone(),
        }
    }

    pub fn cleanup_orphan_spools(&self) -> AppResult<Vec<Uuid>> {
        let valid_job = self.load().ok().flatten().map(|journal| journal.job_id);
        let mut removed = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|_| AppError::new("recoveryUnavailable"))? {
            let entry = entry.map_err(|_| AppError::new("recoveryUnavailable"))?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("wav") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .and_then(|value| Uuid::parse_str(value).ok());
            if let Some(job_id) = stem
                && Some(job_id) != valid_job
            {
                fs::remove_file(path).map_err(|_| AppError::new("recoveryCleanupFailed"))?;
                removed.push(job_id);
            }
        }
        Ok(removed)
    }
}

pub struct RecoveryJournalInput<'a> {
    pub job_id: Uuid,
    pub started_at: &'a str,
    pub duration_ms: u64,
    pub recognition_language: &'a str,
    pub model_pack: &'a str,
    pub model_revision: &'a str,
    pub wav_identity: &'a str,
    pub target_directory: &'a Path,
    pub directory_identity: &'a str,
    pub settings: &'a Settings,
    pub capture_warning: Option<String>,
}

pub fn create_journal(input: RecoveryJournalInput<'_>) -> AppResult<RecoveryJournal> {
    Ok(RecoveryJournal {
        schema_version: 1,
        job_id: input.job_id,
        started_at: input.started_at.to_owned(),
        duration_ms: input.duration_ms,
        recognition_language: input.recognition_language.to_owned(),
        capture_warning: input.capture_warning,
        model: RecoveryModel {
            pack_id: input.model_pack.to_owned(),
            revision: input.model_revision.to_owned(),
        },
        wav: RecoveryWav {
            file_identity: input.wav_identity.to_owned(),
            encoding: "pcmS16Le".into(),
            sample_rate_hz: 16_000,
            channels: 1,
            bits_per_sample: 16,
        },
        output: RecoveryOutput {
            target_directory: path_to_persisted(input.target_directory)?,
            directory_identity: input.directory_identity.to_owned(),
            transcription_format: input.settings.transcription_format.clone(),
            filename_template: input.settings.filename_template.clone(),
            save_audio: input.settings.save_audio,
        },
        publication: PublicationJournal::default(),
    })
}

fn write_atomic_private(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::new("recoveryWriteFailed"))?;
    let temporary = parent.join(format!(".pending-{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|_| AppError::new("recoveryWriteFailed"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| AppError::new("recoveryWriteFailed"))?;
    fs::rename(temporary, path).map_err(|_| AppError::new("recoveryWriteFailed"))?;
    sync_directory(parent)
}

fn sync_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        fs::File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(|_| AppError::new("recoveryWriteFailed"))?;
    }
    Ok(())
}

fn private_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| AppError::new("recoveryUnavailable"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::RecoveryStore;
    use crate::settings::TranscriptionFormat;

    fn journal(temp: &std::path::Path) -> RecoveryJournal {
        let settings = Settings {
            transcription_format: TranscriptionFormat::Txt,
            ..Settings::default()
        };
        create_journal(RecoveryJournalInput {
            job_id: Uuid::parse_str("3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34").unwrap(),
            started_at: "2026-12-31T14:30:25+02:00",
            duration_ms: 42_000,
            recognition_language: "en",
            model_pack: "en-ru-uk",
            model_revision: "fixture-revision-1",
            wav_identity: "wav-identity",
            target_directory: temp,
            directory_identity: "directory-identity",
            settings: &settings,
            capture_warning: Some("recordingIncompleteDeviceLoss".into()),
        })
        .unwrap()
    }

    #[test]
    fn pending_job_survives_restart_without_exposing_audio() {
        let temp = tempfile::tempdir().unwrap();
        let store = RecoveryStore::new(temp.path()).unwrap();
        let entry = journal(temp.path());
        std::fs::write(store.wav_path(entry.job_id), vec![0; 45]).unwrap();
        store.save(&entry).unwrap();

        let reopened = RecoveryStore::new(temp.path()).unwrap();
        let loaded = reopened.load().unwrap().unwrap();
        assert_eq!(loaded.job_id, entry.job_id);
        assert_eq!(
            loaded.capture_warning.as_deref(),
            Some("recordingIncompleteDeviceLoss")
        );
        assert_eq!(RecoveryStore::summary(&loaded).recognition_language, "en");
    }

    #[test]
    fn discard_removes_private_wav_and_journal() {
        let temp = tempfile::tempdir().unwrap();
        let store = RecoveryStore::new(temp.path()).unwrap();
        let entry = journal(temp.path());
        let wav = store.wav_path(entry.job_id);
        std::fs::write(&wav, vec![0; 45]).unwrap();
        store.save(&entry).unwrap();
        store.discard(entry.job_id).unwrap();
        assert!(!wav.exists());
        assert!(!store.journal_path().exists());
    }
}
