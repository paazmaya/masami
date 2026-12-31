use crate::error::{AppError, AppResult};
use crate::filenames;
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct TrustedDirectory {
    path: PathBuf,
    directory: Dir,
    identity: String,
}

#[derive(Clone, Debug)]
pub struct PublishedFile {
    pub candidate_name: String,
    pub display_path: String,
    pub identity: String,
}

pub struct StagedFile {
    pub stage_name: String,
    pub identity: String,
}

impl TrustedDirectory {
    pub fn open(path: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(path).map_err(|_| AppError::new("destinationUnavailable"))?;
        let metadata =
            std::fs::symlink_metadata(path).map_err(|_| AppError::new("destinationUnavailable"))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(AppError::new("destinationUnsafe"));
        }
        let identity = file_identity(&metadata)?;
        let directory = Dir::open_ambient_dir(path, ambient_authority())
            .map_err(|_| AppError::new("destinationUnavailable"))?;
        let actual_identity = file_identity_std(path)?;
        if actual_identity != identity {
            return Err(AppError::new("destinationChanged"));
        }
        Ok(Self {
            path: path.to_owned(),
            directory,
            identity,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn verify_publication_guarantees(&self) -> AppResult<()> {
        let source = format!(".masami-probe-{}.src", Uuid::new_v4());
        let target = format!(".masami-probe-{}.dst", Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = self
            .directory
            .open_with(&source, &options)
            .map_err(|_| AppError::new("filesystemUnsupported"))?;
        if file
            .write_all(b"masami")
            .and_then(|_| file.sync_all())
            .is_err()
        {
            let _ = self.directory.remove_file(&source);
            return Err(AppError::new("filesystemUnsupported"));
        }
        drop(file);
        if self
            .directory
            .hard_link(&source, &self.directory, &target)
            .is_err()
        {
            let _ = self.directory.remove_file(&source);
            return Err(AppError::new("filesystemUnsupported"));
        }
        let identities_match = self
            .directory
            .metadata(&source)
            .and_then(|source_metadata| {
                self.directory.metadata(&target).map(|target_metadata| {
                    cap_file_identity(&source_metadata).ok()
                        == cap_file_identity(&target_metadata).ok()
                })
            })
            .unwrap_or(false);
        let source_removed = self.directory.remove_file(&source).is_ok();
        let target_removed = self.directory.remove_file(&target).is_ok();
        self.sync_directory()?;
        if identities_match && source_removed && target_removed {
            Ok(())
        } else {
            Err(AppError::new("filesystemUnsupported"))
        }
    }

    pub fn available_base(
        &self,
        base: &str,
        transcription_extension: &str,
        save_audio: bool,
    ) -> AppResult<String> {
        for collision_index in 1_u32.. {
            let candidate = if collision_index == 1 {
                base.to_owned()
            } else {
                format!("{base}_{collision_index}")
            };
            let transcript = format!("{candidate}.{transcription_extension}");
            let audio = format!("{candidate}.wav");
            filenames::validate_rendered(&transcript)?;
            if save_audio {
                filenames::validate_rendered(&audio)?;
            }
            let transcript_occupied = self.directory.metadata(&transcript).is_ok();
            let audio_occupied = save_audio && self.directory.metadata(&audio).is_ok();
            if !transcript_occupied && !audio_occupied {
                return Ok(candidate);
            }
        }
        Err(AppError::new("filenameCandidatesExhausted"))
    }

    #[cfg(test)]
    pub fn publish_bytes(&self, name: &str, bytes: &[u8]) -> AppResult<PublishedFile> {
        let staged = self.stage_bytes(bytes)?;
        self.publish_staged(&staged, name)
    }

    pub fn stage_bytes(&self, bytes: &[u8]) -> AppResult<StagedFile> {
        let stage = format!(".masami-{}.stage", Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut staged = self
            .directory
            .open_with(&stage, &options)
            .map_err(|_| AppError::new("outputStageFailed"))?;
        if staged
            .write_all(bytes)
            .and_then(|_| staged.sync_all())
            .is_err()
        {
            let _ = self.directory.remove_file(&stage);
            return Err(AppError::new("outputWriteFailed"));
        }
        let identity = self
            .directory
            .metadata(&stage)
            .and_then(|metadata| cap_file_identity(&metadata).map_err(std::io::Error::other))
            .map_err(|_| AppError::new("outputStageFailed"))?;
        Ok(StagedFile {
            stage_name: stage,
            identity,
        })
    }

    pub fn publish_staged(&self, staged: &StagedFile, name: &str) -> AppResult<PublishedFile> {
        filenames::validate_rendered(name)?;
        let metadata = self
            .directory
            .metadata(&staged.stage_name)
            .map_err(|_| AppError::new("outputStageMissing"))?;
        if cap_file_identity(&metadata)? != staged.identity {
            return Err(AppError::new("outputStageIdentityChanged"));
        }
        match self
            .directory
            .hard_link(&staged.stage_name, &self.directory, name)
        {
            Ok(()) => {
                if self.directory.remove_file(&staged.stage_name).is_err() {
                    tracing::warn!(code = "outputCleanupFailed");
                }
                self.sync_directory()?;
                let metadata = self
                    .directory
                    .metadata(name)
                    .map_err(|_| AppError::new("outputVerificationFailed"))?;
                Ok(PublishedFile {
                    candidate_name: name.to_owned(),
                    display_path: self.path.join(name).to_string_lossy().into_owned(),
                    identity: cap_file_identity(&metadata)?,
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = self.directory.remove_file(&staged.stage_name);
                Err(AppError::new("outputNameOccupied"))
            }
            Err(_) => {
                let _ = self.directory.remove_file(&staged.stage_name);
                Err(AppError::new("outputPublishFailed"))
            }
        }
    }

    pub fn reconcile(&self, name: &str, expected_identity: &str) -> AppResult<bool> {
        let metadata = match self.directory.metadata(name) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(AppError::new("outputReconcileFailed")),
        };
        Ok(cap_file_identity(&metadata)? == expected_identity)
    }

    fn sync_directory(&self) -> AppResult<()> {
        #[cfg(unix)]
        {
            use std::fs::File;
            File::open(&self.path)
                .and_then(|file| file.sync_all())
                .map_err(|_| AppError::new("outputDirectorySyncFailed"))?;
        }
        Ok(())
    }
}

pub fn effective_target(saved: Option<&str>, documents: &Path) -> AppResult<PathBuf> {
    if let Some(saved) = saved {
        return Ok(crate::settings::persisted_path(saved));
    }
    Ok(documents.join("masami-transcriptions"))
}

fn file_identity_std(path: &Path) -> AppResult<String> {
    let metadata = std::fs::metadata(path).map_err(|_| AppError::new("destinationUnavailable"))?;
    file_identity(&metadata)
}

fn cap_file_identity(metadata: &cap_std::fs::Metadata) -> AppResult<String> {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        return Ok(format!("unix:{}:{}", metadata.dev(), metadata.ino()));
    }
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        return Ok(format!(
            "windows:{}:{}",
            metadata.volume_serial_number().unwrap_or_default(),
            metadata.file_index().unwrap_or_default()
        ));
    }
    #[allow(unreachable_code)]
    Err(AppError::new("filesystemUnsupported"))
}

fn file_identity(metadata: &std::fs::Metadata) -> AppResult<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return Ok(format!("unix:{}:{}", metadata.dev(), metadata.ino()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return Ok(format!(
            "windows:{}:{}",
            metadata.volume_serial_number().unwrap_or_default(),
            metadata.file_index().unwrap_or_default()
        ));
    }
    #[allow(unreachable_code)]
    Err(AppError::new("filesystemUnsupported"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_without_replacing() {
        let temp = tempfile::tempdir().unwrap();
        let directory = TrustedDirectory::open(temp.path()).unwrap();
        directory.publish_bytes("transcript.txt", b"one").unwrap();
        assert_eq!(
            directory
                .publish_bytes("transcript.txt", b"two")
                .unwrap_err()
                .code,
            "outputNameOccupied"
        );
        assert_eq!(
            std::fs::read(temp.path().join("transcript.txt")).unwrap(),
            b"one"
        );
    }

    #[test]
    fn skips_collisions_for_both_outputs() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("meeting.wav"), b"occupied").unwrap();
        let directory = TrustedDirectory::open(temp.path()).unwrap();
        assert_eq!(
            directory.available_base("meeting", "txt", true).unwrap(),
            "meeting_2"
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_replace_a_symlink_at_the_final_name() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, b"outside").unwrap();
        symlink(&outside_file, temp.path().join("result.txt")).unwrap();
        let directory = TrustedDirectory::open(temp.path()).unwrap();
        assert_eq!(
            directory
                .publish_bytes("result.txt", b"inside")
                .unwrap_err()
                .code,
            "outputNameOccupied"
        );
        assert_eq!(std::fs::read(outside_file).unwrap(), b"outside");
    }
}
