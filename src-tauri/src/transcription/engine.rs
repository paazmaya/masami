use crate::error::{AppError, AppResult};
use crate::transcription::models::{ModelManager, PackCatalog};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tinyasr::{Files, Models, Transcription};

pub trait TranscriptionEngine: Send + Sync {
    fn prepare(&self, pack: &PackCatalog) -> AppResult<()>;

    fn transcribe(
        &self,
        wav_path: &Path,
        pack: &PackCatalog,
        language: &str,
    ) -> AppResult<Option<String>>;
}

pub struct TinyAsrEngine {
    manager: Arc<ModelManager>,
    loaded: Mutex<HashMap<(String, String), Arc<Models>>>,
}

impl TinyAsrEngine {
    pub fn new(manager: Arc<ModelManager>) -> Self {
        Self {
            manager,
            loaded: Mutex::new(HashMap::new()),
        }
    }

    fn models(&self, pack: &PackCatalog) -> AppResult<Arc<Models>> {
        let key = (pack.pack_id.clone(), pack.revision.clone());
        if let Some(models) = self
            .loaded
            .lock()
            .map_err(|_| AppError::new("modelLoadFailed"))?
            .get(&key)
            .cloned()
        {
            return Ok(models);
        }
        let asr = self.manager.verified_model_bytes(pack)?;
        let vad = self.manager.verified_vad_bytes()?;
        let paragraph = self.manager.verified_paragraph_bytes()?;
        let mut models = Models::load(Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|_| AppError::new("modelLoadFailed"))?;
        models
            .set_para(Some(&paragraph))
            .map_err(|_| AppError::new("modelLoadFailed"))?;
        models.set_threads(4);
        let models = Arc::new(models);
        self.loaded
            .lock()
            .map_err(|_| AppError::new("modelLoadFailed"))?
            .insert(key, models.clone());
        Ok(models)
    }
}

impl TranscriptionEngine for TinyAsrEngine {
    fn prepare(&self, pack: &PackCatalog) -> AppResult<()> {
        self.models(pack).map(|_| ())
    }

    fn transcribe(
        &self,
        wav_path: &Path,
        pack: &PackCatalog,
        language: &str,
    ) -> AppResult<Option<String>> {
        let models = self.models(pack)?;
        let mut reader =
            hound::WavReader::open(wav_path).map_err(|_| AppError::new("recoveryWavInvalid"))?;
        let spec = reader.spec();
        if spec.channels != 1
            || spec.sample_rate != tinyasr::SAMPLE_RATE
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err(AppError::new("recoveryWavFormatInvalid"));
        }
        if !models
            .langs()
            .iter()
            .any(|supported| supported.eq_ignore_ascii_case(language))
        {
            return Err(AppError::new("modelLanguageUnsupported"));
        }
        let audio = reader
            .samples::<i16>()
            .map(|sample| {
                sample
                    .map(|value| f32::from(value) / 32_768.0)
                    .map_err(|_| AppError::new("recoveryWavInvalid"))
            })
            .collect::<AppResult<Vec<_>>>()?;
        let transcription = Transcription::new(&models, &audio, &[language], tinyasr::DEFAULT_BEAM);
        let words: Vec<_> = transcription.collect();
        let text = words
            .into_iter()
            .flatten()
            .fold(String::new(), |mut output, word| {
                if !output.is_empty() && !word.join {
                    output.push(' ');
                }
                output.push_str(&word.text);
                output
            });
        let text = text.trim().to_owned();
        if text.is_empty() {
            Ok(None)
        } else {
            Ok(Some(text))
        }
    }
}
