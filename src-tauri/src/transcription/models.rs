use crate::error::{AppError, AppResult};
use flate2::read::GzDecoder;
use fs2::available_space;
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Runtime};
use uuid::Uuid;

const CATALOG: &str = include_str!("model-catalog.json");
pub const TINYASR_RUNTIME_REVISION: &str = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84";
pub const MODEL_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    common: HashMap<String, Artifact>,
    packs: Vec<PackCatalog>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Language {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackCatalog {
    pub pack_id: String,
    pub languages: Vec<Language>,
    pub revision: String,
    pub model: Artifact,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub download_id: Uuid,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPack {
    pub pack_id: String,
    pub languages: Vec<Language>,
    pub pinned_revision: String,
    pub installed_revision: Option<String>,
    pub download_size_bytes: u64,
    pub on_disk_bytes: u64,
    pub status: String,
    pub available: bool,
    #[serde(rename = "inUse")]
    pub in_use: bool,
    pub download: Option<DownloadProgress>,
    pub error: Option<crate::error::AppError>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsSnapshot {
    pub models_revision: u64,
    pub packs: Vec<ModelPack>,
}

#[derive(Clone, Debug, Default)]
struct RuntimePack {
    download: Option<DownloadProgress>,
    cancelled: Option<Arc<AtomicBool>>,
    error: Option<crate::error::AppError>,
    in_use: bool,
}

#[derive(Debug)]
struct ModelState {
    revision: u64,
    packs: HashMap<String, RuntimePack>,
}

pub struct ModelManager {
    root: PathBuf,
    catalog: Catalog,
    state: Mutex<ModelState>,
    active_downloads: AtomicUsize,
}

struct DownloadContext<'a, R: Runtime> {
    app: &'a tauri::AppHandle<R>,
    client: &'a reqwest::Client,
    pack_id: &'a str,
    download_id: Uuid,
    cancelled: &'a Arc<AtomicBool>,
    transferred: &'a mut u64,
}

impl ModelManager {
    pub fn new(data_dir: &Path) -> AppResult<Self> {
        let root = data_dir.join("models");
        fs::create_dir_all(&root).map_err(|_| AppError::new("modelCacheUnavailable"))?;
        private_directory(&root)?;
        let catalog: Catalog =
            serde_json::from_str(CATALOG).map_err(|_| AppError::new("modelCatalogInvalid"))?;
        Ok(Self {
            root,
            catalog,
            state: Mutex::new(ModelState {
                revision: 0,
                packs: HashMap::new(),
            }),
            active_downloads: AtomicUsize::new(0),
        })
    }

    pub fn snapshot(&self) -> AppResult<ModelsSnapshot> {
        let state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let packs = self
            .catalog
            .packs
            .iter()
            .map(|pack| {
                let runtime = state.packs.get(&pack.pack_id).cloned().unwrap_or_default();
                let installed = self.is_installed(pack);
                let old_revision = (!installed)
                    .then(|| self.older_installed_revision(pack))
                    .flatten();
                let available = installed && self.common_installed();
                let status = if runtime.download.is_some() {
                    "downloading"
                } else if runtime.in_use {
                    "inUse"
                } else if installed {
                    "downloaded"
                } else if old_revision.is_some() {
                    "updateAvailable"
                } else if runtime.error.is_some() {
                    "failed"
                } else {
                    "notDownloaded"
                };
                ModelPack {
                    pack_id: pack.pack_id.clone(),
                    languages: pack.languages.clone(),
                    pinned_revision: pack.revision.clone(),
                    installed_revision: if installed {
                        Some(pack.revision.clone())
                    } else {
                        old_revision
                    },
                    download_size_bytes: pack.model.size_bytes,
                    on_disk_bytes: self.on_disk_bytes(&pack.pack_id),
                    status: status.into(),
                    available,
                    in_use: runtime.in_use,
                    download: runtime.download,
                    error: runtime.error,
                }
            })
            .collect();
        Ok(ModelsSnapshot {
            models_revision: state.revision,
            packs,
        })
    }

    pub fn catalog_for_language(&self, language_id: &str) -> Option<PackCatalog> {
        self.catalog
            .packs
            .iter()
            .filter(|pack| {
                pack.languages
                    .iter()
                    .any(|language| language.id == language_id)
            })
            .find(|pack| self.is_installed(pack) && self.common_installed())
            .cloned()
    }

    pub fn available_language(&self, language_id: &str) -> bool {
        self.catalog_for_language(language_id).is_some()
    }

    pub fn pack(&self, pack_id: &str) -> AppResult<PackCatalog> {
        self.catalog
            .packs
            .iter()
            .find(|pack| pack.pack_id == pack_id)
            .cloned()
            .ok_or_else(|| AppError::new("modelNotFound"))
    }

    pub fn acquire(&self, pack_id: &str) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let runtime = state.packs.entry(pack_id.to_owned()).or_default();
        if runtime.download.is_some() {
            return Err(AppError::new("modelDownloadInProgress"));
        }
        runtime.in_use = true;
        state.revision += 1;
        Ok(())
    }

    pub fn release(&self, pack_id: &str) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        if let Some(runtime) = state.packs.get_mut(pack_id) {
            runtime.in_use = false;
            state.revision += 1;
        }
        Ok(())
    }

    pub fn cancel(&self, pack_id: &str, download_id: Uuid) -> AppResult<()> {
        let state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let runtime = state
            .packs
            .get(pack_id)
            .ok_or_else(|| AppError::new("modelDownloadNotFound"))?;
        if runtime
            .download
            .as_ref()
            .is_none_or(|download| download.download_id != download_id)
        {
            return Err(AppError::new("modelDownloadNotFound"));
        }
        if let Some(cancelled) = &runtime.cancelled {
            cancelled.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    pub fn cancel_all(&self) {
        if let Ok(state) = self.state.lock() {
            for runtime in state.packs.values() {
                if let Some(cancelled) = &runtime.cancelled {
                    cancelled.store(true, Ordering::SeqCst);
                }
            }
        }
    }

    pub fn downloads_active(&self) -> bool {
        self.active_downloads.load(Ordering::SeqCst) > 0
    }

    pub fn begin_download(&self, pack_id: &str) -> AppResult<(PackCatalog, Uuid, Arc<AtomicBool>)> {
        let pack = self.pack(pack_id)?;
        let required = pack.model.size_bytes
            + self
                .catalog
                .common
                .values()
                .map(|artifact| artifact.size_bytes)
                .sum::<u64>();
        let available =
            available_space(&self.root).map_err(|_| AppError::new("modelDiskSpaceUnknown"))?;
        if available < required.saturating_mul(3) {
            return Err(AppError::new("modelDiskSpaceInsufficient"));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let runtime = state.packs.entry(pack_id.to_owned()).or_default();
        if runtime.download.is_some() {
            return Err(AppError::new("modelDownloadInProgress"));
        }
        if runtime.in_use {
            return Err(AppError::new("modelInUse"));
        }
        if self.active_downloads.load(Ordering::SeqCst) >= 2 {
            return Err(AppError::new("modelDownloadLimitReached"));
        }
        let download_id = Uuid::new_v4();
        let cancelled = Arc::new(AtomicBool::new(false));
        runtime.download = Some(DownloadProgress {
            download_id,
            received_bytes: 0,
            total_bytes: required,
        });
        runtime.cancelled = Some(cancelled.clone());
        runtime.error = None;
        state.revision += 1;
        self.active_downloads.fetch_add(1, Ordering::SeqCst);
        Ok((pack, download_id, cancelled))
    }

    pub fn finish_download(
        &self,
        pack_id: &str,
        download_id: Uuid,
        error: Option<AppError>,
    ) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let runtime = state
            .packs
            .get_mut(pack_id)
            .ok_or_else(|| AppError::new("modelDownloadNotFound"))?;
        if runtime
            .download
            .as_ref()
            .is_some_and(|download| download.download_id == download_id)
        {
            self.active_downloads.fetch_sub(1, Ordering::SeqCst);
            runtime.download = None;
            runtime.cancelled = None;
            runtime.error = error;
            state.revision += 1;
        }
        Ok(())
    }

    pub fn update_progress(
        &self,
        pack_id: &str,
        download_id: Uuid,
        received_bytes: u64,
    ) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        let Some(download) = state
            .packs
            .get_mut(pack_id)
            .and_then(|pack| pack.download.as_mut())
        else {
            return Ok(());
        };
        if download.download_id != download_id {
            return Ok(());
        }
        download.received_bytes = received_bytes;
        state.revision += 1;
        Ok(())
    }

    pub async fn download<R: Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        pack: PackCatalog,
        download_id: Uuid,
        cancelled: Arc<AtomicBool>,
    ) -> AppResult<()> {
        let client = reqwest::Client::builder()
            .redirect(Policy::custom(|attempt| {
                let host = attempt.url().host_str().unwrap_or_default();
                if attempt.previous().len() >= 5
                    || attempt.url().scheme() != "https"
                    || !(host == "huggingface.co"
                        || host.ends_with(".huggingface.co")
                        || host.ends_with(".hf.co")
                        || host == "cas-bridge.xethub.hf.co")
                {
                    attempt.error(AppError::new("modelRedirectRejected"))
                } else {
                    attempt.follow()
                }
            }))
            .https_only(true)
            .build()
            .map_err(|_| AppError::new("modelClientUnavailable"))?;
        let mut transferred = 0;
        let mut context = DownloadContext {
            app,
            client: &client,
            pack_id: &pack.pack_id,
            download_id,
            cancelled: &cancelled,
            transferred: &mut transferred,
        };
        self.download_artifact(&mut context, &pack.model, self.pack_path(&pack))
            .await?;
        for (name, artifact) in &self.catalog.common {
            let target = self.common_path(name, &pack.revision);
            self.download_artifact(&mut context, artifact, target)
                .await?;
        }
        Ok(())
    }

    pub fn delete(&self, pack_id: &str) -> AppResult<()> {
        let pack = self.pack(pack_id)?;
        let state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        if state
            .packs
            .get(pack_id)
            .is_some_and(|runtime| runtime.in_use)
        {
            return Err(AppError::new("modelInUse"));
        }
        if state
            .packs
            .get(pack_id)
            .is_some_and(|runtime| runtime.download.is_some())
        {
            return Err(AppError::new("modelDownloadInProgress"));
        }
        drop(state);
        let directory = self.root.join(&pack.pack_id);
        if directory.exists() {
            fs::remove_dir_all(directory).map_err(|_| AppError::new("modelDeleteFailed"))?;
        }
        self.bump_revision()
    }

    pub fn verified_model_bytes(&self, pack: &PackCatalog) -> AppResult<Vec<u8>> {
        let compressed = self.verify_file(&self.pack_path(pack), &pack.model)?;
        decode_gzip(&compressed, "modelIntegrityFailed")
    }

    pub fn verified_vad_bytes(&self) -> AppResult<Vec<u8>> {
        self.verified_common_bytes("silero_vad.onnx.gz")
    }

    pub fn verified_paragraph_bytes(&self) -> AppResult<Vec<u8>> {
        self.verified_common_bytes("tinypar.tpar.gz")
    }

    fn verified_common_bytes(&self, name: &str) -> AppResult<Vec<u8>> {
        let artifact = self
            .catalog
            .common
            .get(name)
            .ok_or_else(|| AppError::new("modelCatalogInvalid"))?;
        let compressed = self.verify_file(&self.common_path(name, MODEL_REVISION), artifact)?;
        decode_gzip(&compressed, "modelIntegrityFailed")
    }

    async fn download_artifact<R: Runtime>(
        &self,
        context: &mut DownloadContext<'_, R>,
        artifact: &Artifact,
        target: PathBuf,
    ) -> AppResult<()> {
        if target.exists() && self.verify_file(&target, artifact).is_ok() {
            return Ok(());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|_| AppError::new("modelCacheUnavailable"))?;
            private_directory(parent)?;
        }
        let temporary = target.with_file_name(format!(
            ".{}-{}.part",
            target
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("model"),
            Uuid::new_v4()
        ));
        let mut response = context
            .client
            .get(&artifact.url)
            .send()
            .await
            .map_err(|_| AppError::new("modelDownloadFailed"))?;
        if !response.status().is_success() {
            return Err(AppError::new("modelDownloadFailed"));
        }
        let announced_size = response.content_length();
        if announced_size.is_some_and(|size| size != artifact.size_bytes) {
            return Err(AppError::new("modelSizeMismatch"));
        }
        let mut file = private_output(&temporary)?;
        let mut received = 0_u64;
        let mut hasher = Sha256::new();
        let mut last_milestone = 0_u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| AppError::new("modelDownloadFailed"))?
        {
            if context.cancelled.load(Ordering::SeqCst) {
                drop(file);
                let _ = fs::remove_file(&temporary);
                return Err(AppError::new("modelDownloadCancelled"));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .map_err(|_| AppError::new("modelWriteFailed"))?;
            received += chunk.len() as u64;
            *context.transferred += chunk.len() as u64;
            if received > artifact.size_bytes {
                drop(file);
                let _ = fs::remove_file(&temporary);
                return Err(AppError::new("modelSizeMismatch"));
            }
            self.update_progress(context.pack_id, context.download_id, *context.transferred)?;
            let milestone = *context.transferred / (1024 * 1024);
            if milestone == last_milestone {
                continue;
            }
            last_milestone = milestone;
            let payload = serde_json::json!({
                "modelsRevision": self.revision()?,
                "packId": context.pack_id,
                "downloadId": context.download_id,
                "receivedBytes": *context.transferred,
                "totalBytes": self.total_for_pack(context.pack_id)?
            });
            context
                .app
                .emit("model-download-progress", payload)
                .map_err(|_| AppError::new("internalError"))?;
        }
        file.sync_all()
            .map_err(|_| AppError::new("modelWriteFailed"))?;
        if received != artifact.size_bytes {
            let _ = fs::remove_file(&temporary);
            return Err(AppError::new("modelSizeMismatch"));
        }
        if hex::encode(hasher.finalize()) != artifact.sha256 {
            let _ = fs::remove_file(&temporary);
            return Err(AppError::new("modelHashMismatch"));
        }
        fs::rename(&temporary, &target).map_err(|_| AppError::new("modelPublishFailed"))?;
        sync_directory(
            target
                .parent()
                .ok_or_else(|| AppError::new("modelPublishFailed"))?,
        )?;
        Ok(())
    }

    fn verify_file(&self, path: &Path, artifact: &Artifact) -> AppResult<Vec<u8>> {
        let bytes = fs::read(path).map_err(|_| AppError::new("modelUnavailable"))?;
        if bytes.len() as u64 != artifact.size_bytes {
            return Err(AppError::new("modelSizeMismatch"));
        }
        let digest = Sha256::digest(&bytes);
        if hex::encode(digest) != artifact.sha256 {
            return Err(AppError::new("modelHashMismatch"));
        }
        Ok(bytes)
    }

    fn revision(&self) -> AppResult<u64> {
        self.state
            .lock()
            .map(|state| state.revision)
            .map_err(|_| AppError::new("internalError"))
    }

    fn is_installed(&self, pack: &PackCatalog) -> bool {
        self.verify_file(&self.pack_path(pack), &pack.model).is_ok()
    }

    fn older_installed_revision(&self, pack: &PackCatalog) -> Option<String> {
        let root = self.root.join(&pack.pack_id);
        let mut revisions = fs::read_dir(root)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|revision| revision != &pack.revision)
            .collect::<Vec<_>>();
        revisions.sort();
        revisions.pop()
    }

    fn on_disk_bytes(&self, pack_id: &str) -> u64 {
        directory_size(&self.root.join(pack_id))
    }

    fn common_installed(&self) -> bool {
        self.catalog.common.iter().all(|(name, artifact)| {
            self.verify_file(&self.common_path(name, MODEL_REVISION), artifact)
                .is_ok()
        })
    }

    fn pack_path(&self, pack: &PackCatalog) -> PathBuf {
        self.root
            .join(&pack.pack_id)
            .join(&pack.revision)
            .join(format!("{}.tzf.gz", pack.pack_id))
    }

    fn common_path(&self, name: &str, revision: &str) -> PathBuf {
        self.root.join("common").join(revision).join(name)
    }

    fn total_for_pack(&self, pack_id: &str) -> AppResult<u64> {
        let pack = self.pack(pack_id)?;
        Ok(pack.model.size_bytes
            + self
                .catalog
                .common
                .values()
                .map(|artifact| artifact.size_bytes)
                .sum::<u64>())
    }

    fn bump_revision(&self) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::new("internalError"))?;
        state.revision += 1;
        Ok(())
    }
}

fn decode_gzip(bytes: &[u8], error: &str) -> AppResult<Vec<u8>> {
    let mut decoder = GzDecoder::new(bytes);
    let mut decoded = Vec::new();
    decoder
        .read_to_end(&mut decoded)
        .map_err(|_| AppError::new(error))?;
    if decoded.is_empty() {
        return Err(AppError::new(error));
    }
    Ok(decoded)
}

fn private_output(path: &Path) -> AppResult<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|_| AppError::new("modelWriteFailed"))
}

fn sync_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|_| AppError::new("modelPublishFailed"))?;
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn private_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| AppError::new("modelCacheUnavailable"))?;
    }

    Ok(())
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                return 0;
            };
            if metadata.is_dir() {
                directory_size(&path)
            } else if metadata.is_file() {
                metadata.len()
            } else {
                0
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn pinned_catalog_contains_all_runtime_packs() {
        let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
        assert_eq!(catalog.packs.len(), 38);
        assert!(
            catalog
                .packs
                .iter()
                .any(|pack| { pack.languages.iter().any(|language| language.id == "fi") })
        );
        assert!(catalog.packs.iter().all(|pack| {
            pack.revision == MODEL_REVISION
                && pack.model.sha256.len() == 64
                && pack.model.url.contains(MODEL_REVISION)
        }));
    }

    #[test]
    fn refuses_corrupted_cached_model_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let manager = ModelManager::new(temp.path()).unwrap();
        let artifact = Artifact {
            url: "https://example.invalid/model".into(),
            size_bytes: 4,
            sha256: hex::encode(Sha256::digest(b"good")),
        };
        let path = temp.path().join("model.bin");
        fs::write(&path, b"evil").unwrap();
        assert_eq!(
            manager.verify_file(&path, &artifact).unwrap_err().code,
            "modelHashMismatch"
        );
    }
}
