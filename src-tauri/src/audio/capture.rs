use crate::audio::permission::probe_default_input;
use crate::audio::resample::ResamplerWorker;
use crate::audio::wav::PcmWriter;
use crate::error::{AppError, AppResult};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{SampleFormat, Stream};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CHANNEL_CAPACITY: usize = 512;
pub const MAX_RECORDING_SECONDS: u64 = 14_400;

#[derive(Debug)]
pub struct CaptureStats {
    pub duration_ms: u64,
    pub callback_error: Option<String>,
    pub duration_cap_reached: bool,
}

pub struct CaptureHandle {
    stream: Stream,
    queue_sender: Sender<Vec<f32>>,
    overflow_count: Arc<AtomicUsize>,
    callback_error: Arc<Mutex<Option<String>>>,
    captured_samples: Arc<AtomicU64>,
    duration_cap_reached: Arc<AtomicBool>,
    started_at: Instant,
    worker: JoinHandle<AppResult<u64>>,
}

impl CaptureHandle {
    pub fn start(path: PathBuf) -> AppResult<Self> {
        let device = probe_default_input()?;
        let config = device
            .default_input_config()
            .map_err(|_| AppError::new("microphoneConfigurationUnavailable"))?;
        let sample_rate = config.sample_rate();
        let channels = config.channels() as usize;
        let stream_config = config.config();
        let overflow_count = Arc::new(AtomicUsize::new(0));
        let callback_error = Arc::new(Mutex::new(None));
        let captured_samples = Arc::new(AtomicU64::new(0));
        let duration_cap_reached = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = bounded(CHANNEL_CAPACITY);
        let worker = spawn_worker(path, receiver, sample_rate, channels);

        let stream = match config.sample_format() {
            SampleFormat::F32 => build_stream::<f32>(
                &device,
                &stream_config,
                CaptureCallbackState {
                    sender: sender.clone(),
                    overflow_count: overflow_count.clone(),
                    callback_error: callback_error.clone(),
                    captured_samples: captured_samples.clone(),
                    duration_cap_reached: duration_cap_reached.clone(),
                    sample_rate,
                    channels,
                },
            )?,
            SampleFormat::I16 => build_stream::<i16>(
                &device,
                &stream_config,
                CaptureCallbackState {
                    sender: sender.clone(),
                    overflow_count: overflow_count.clone(),
                    callback_error: callback_error.clone(),
                    captured_samples: captured_samples.clone(),
                    duration_cap_reached: duration_cap_reached.clone(),
                    sample_rate,
                    channels,
                },
            )?,
            SampleFormat::U16 => build_stream::<u16>(
                &device,
                &stream_config,
                CaptureCallbackState {
                    sender: sender.clone(),
                    overflow_count: overflow_count.clone(),
                    callback_error: callback_error.clone(),
                    captured_samples: captured_samples.clone(),
                    duration_cap_reached: duration_cap_reached.clone(),
                    sample_rate,
                    channels,
                },
            )?,
            other => {
                return Err(AppError::with_context(
                    "microphoneFormatUnsupported",
                    [("sampleFormat".into(), format!("{other:?}"))],
                ));
            }
        };
        stream
            .play()
            .map_err(|_| AppError::new("microphoneStartFailed"))?;
        Ok(Self {
            stream,
            queue_sender: sender,
            overflow_count,
            callback_error,
            captured_samples,
            duration_cap_reached,
            started_at: Instant::now(),
            worker,
        })
    }

    pub fn stop(self) -> AppResult<CaptureStats> {
        let captured_samples = self.captured_samples();
        let duration_cap_reached = self.duration_cap_reached.load(Ordering::SeqCst)
            || self.started_at.elapsed() >= Duration::from_secs(MAX_RECORDING_SECONDS);
        let _ = self.stream.pause();
        drop(self.stream);
        drop(self.queue_sender);
        let callback_error = self
            .callback_error
            .lock()
            .map_err(|_| AppError::new("internalError"))?
            .clone();
        let samples = self
            .worker
            .join()
            .map_err(|_| AppError::new("audioWorkerFailed"))??;
        tracing::debug!(samples, captured_samples);
        if self.overflow_count.load(Ordering::SeqCst) > 0 {
            return Err(AppError::new("audioBufferOverflow"));
        }
        Ok(CaptureStats {
            duration_ms: samples.saturating_mul(1_000) / 16_000,
            callback_error,
            duration_cap_reached,
        })
    }

    pub fn needs_stop(&self) -> bool {
        self.duration_cap_reached.load(Ordering::SeqCst)
            || self.started_at.elapsed() >= Duration::from_secs(MAX_RECORDING_SECONDS)
            || self
                .callback_error
                .lock()
                .is_ok_and(|error| error.is_some())
    }

    fn captured_samples(&self) -> u64 {
        self.captured_samples.load(Ordering::Relaxed)
    }
}

trait InputSample: cpal::SizedSample {
    fn to_f32(self) -> f32;
}

impl InputSample for f32 {
    fn to_f32(self) -> f32 {
        self
    }
}

impl InputSample for i16 {
    fn to_f32(self) -> f32 {
        f32::from(self) / i16::MAX as f32
    }
}

impl InputSample for u16 {
    fn to_f32(self) -> f32 {
        ((f32::from(self) / u16::MAX as f32) * 2.0) - 1.0
    }
}

#[derive(Clone)]
struct CaptureCallbackState {
    sender: Sender<Vec<f32>>,
    overflow_count: Arc<AtomicUsize>,
    callback_error: Arc<Mutex<Option<String>>>,
    captured_samples: Arc<AtomicU64>,
    duration_cap_reached: Arc<AtomicBool>,
    sample_rate: u32,
    channels: usize,
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    state: CaptureCallbackState,
) -> AppResult<Stream>
where
    T: InputSample,
{
    let error_state = state.clone();
    device
        .build_input_stream(
            *config,
            move |data: &[T], _| {
                let frames = data.len() / state.channels;
                let previous = state
                    .captured_samples
                    .fetch_add(frames as u64, Ordering::Relaxed);
                let maximum = MAX_RECORDING_SECONDS * u64::from(state.sample_rate);
                if previous + frames as u64 > maximum {
                    state.duration_cap_reached.store(true, Ordering::SeqCst);
                    return;
                }
                let samples = data.iter().copied().map(InputSample::to_f32).collect();
                if state.sender.try_send(samples).is_err() {
                    state.overflow_count.fetch_add(1, Ordering::Relaxed);
                }
            },
            move |error| {
                if let Ok(mut stored) = error_state.callback_error.lock()
                    && stored.is_none()
                {
                    *stored = Some(error.to_string());
                }
            },
            None,
        )
        .map_err(|_| AppError::new("microphoneStartFailed"))
}

fn spawn_worker(
    path: PathBuf,
    receiver: Receiver<Vec<f32>>,
    sample_rate: u32,
    channels: usize,
) -> JoinHandle<AppResult<u64>> {
    std::thread::spawn(move || {
        let mut writer = PcmWriter::create(&path)?;
        let mut resampler = ResamplerWorker::new(sample_rate as usize, channels)?;
        while let Ok(chunk) = receiver.recv() {
            let converted = resampler.push(&chunk)?;
            writer.write(&converted)?;
        }
        let tail = resampler.finish()?;
        writer.write(&tail)?;
        writer.finish()
    })
}
