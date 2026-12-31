use crate::error::{AppError, AppResult};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::fs::OpenOptions;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub struct PcmWriter {
    writer: WavWriter<BufWriter<std::fs::File>>,
    path: PathBuf,
    samples: u64,
}

impl PcmWriter {
    pub fn create(path: &Path) -> AppResult<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .map_err(|_| AppError::new("privateAudioWriteFailed"))?;
        let writer = WavWriter::new(
            BufWriter::new(file),
            WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            },
        )
        .map_err(|_| AppError::new("privateAudioWriteFailed"))?;
        Ok(Self {
            writer,
            path: path.to_owned(),
            samples: 0,
        })
    }

    pub fn write(&mut self, samples: &[f32]) -> AppResult<()> {
        for &sample in samples {
            let scaled = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            self.writer
                .write_sample(scaled)
                .map_err(|_| AppError::new("privateAudioWriteFailed"))?;
        }
        self.samples += samples.len() as u64;
        Ok(())
    }

    pub fn finish(self) -> AppResult<u64> {
        self.writer
            .finalize()
            .map_err(|_| AppError::new("privateAudioFinaliseFailed"))?;
        std::fs::File::open(&self.path)
            .and_then(|file| file.sync_all())
            .map_err(|_| AppError::new("privateAudioFinaliseFailed"))?;
        Ok(self.samples)
    }
}
