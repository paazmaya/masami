use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupStateFile {
    schema_version: u16,
    complete: bool,
}

pub struct SetupState {
    path: PathBuf,
}

impl SetupState {
    pub fn load(data_dir: &std::path::Path) -> AppResult<Self> {
        fs::create_dir_all(data_dir).map_err(|_| AppError::new("appStateUnavailable"))?;
        Ok(Self {
            path: data_dir.join("setup.json"),
        })
    }

    pub fn complete(&self) -> bool {
        let Ok(bytes) = fs::read(&self.path) else {
            return false;
        };
        serde_json::from_slice::<SetupStateFile>(&bytes)
            .is_ok_and(|state| state.schema_version == 1 && state.complete)
    }

    pub fn mark_complete(&self) -> AppResult<()> {
        let bytes = serde_json::to_vec_pretty(&SetupStateFile {
            schema_version: 1,
            complete: true,
        })
        .map_err(|_| AppError::new("appStateWriteFailed"))?;
        crate::settings::write_private_atomic(&self.path, &bytes)
    }
}
