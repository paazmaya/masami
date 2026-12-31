use crate::error::{AppError, AppResult};
use rubato::{Fft, FixedSync, Indexing, Resampler, audioadapter_buffers::owned::InterleavedOwned};

pub struct ResamplerWorker {
    channels: usize,
    input_rate: usize,
    resampler: Fft<f32>,
    pending: Vec<f32>,
}

impl ResamplerWorker {
    pub fn new(input_rate: usize, channels: usize) -> AppResult<Self> {
        let resampler = Fft::new(input_rate, 16_000, 1024, channels, FixedSync::Input)
            .map_err(|_| AppError::new("audioResamplerUnavailable"))?;
        Ok(Self {
            channels,
            input_rate,
            resampler,
            pending: Vec::new(),
        })
    }

    pub fn push(&mut self, interleaved: &[f32]) -> AppResult<Vec<f32>> {
        self.pending.extend_from_slice(interleaved);
        let mut output = Vec::new();
        loop {
            let needed = self.resampler.input_frames_next();
            if self.pending.len() < needed * self.channels {
                break;
            }
            let input = self.pending.drain(..needed * self.channels).collect();
            let input = InterleavedOwned::new_from(input, self.channels, needed)
                .map_err(|_| AppError::new("audioResampleFailed"))?;
            let converted = self
                .resampler
                .process(&input, None)
                .map_err(|_| AppError::new("audioResampleFailed"))?;
            append_mono(&converted.take_data(), self.channels, &mut output);
        }
        Ok(output)
    }

    pub fn finish(mut self) -> AppResult<Vec<f32>> {
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let frames = self.pending.len() / self.channels;
        let input =
            InterleavedOwned::new_from(std::mem::take(&mut self.pending), self.channels, frames)
                .map_err(|_| AppError::new("audioResampleFailed"))?;
        let converted = self
            .resampler
            .process(&input, Some(&Indexing::new().partial_len(frames)))
            .map_err(|_| AppError::new("audioResampleFailed"))?;
        let mut output = Vec::new();
        let expected = frames.saturating_mul(16_000).div_ceil(self.input_rate);
        let converted = converted.take_data();
        append_mono(&converted, self.channels, &mut output);
        output.truncate(expected);
        Ok(output)
    }

    #[allow(dead_code)]
    pub fn input_rate(&self) -> usize {
        self.input_rate
    }
}

fn append_mono(interleaved: &[f32], channels: usize, output: &mut Vec<f32>) {
    if channels == 0 {
        return;
    }
    for frame in interleaved.chunks_exact(channels) {
        let sample = frame.iter().sum::<f32>() / channels as f32;
        output.push(sample);
    }
}
