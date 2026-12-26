use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use handy_cpal as cpal;
use rubato::{FftFixedIn, Resampler};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub mod conversation;

pub const SAMPLE_RATE: u32 = 16_000;
const MAX_SECONDS: usize = 300;
const STOP_TAIL: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_millis(10);
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}
pub struct Clip {
    pub samples: Vec<f32>,
    pub rms: f32,
    pub peak: f32,
}
impl Clip {
    pub fn duration_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / u64::from(SAMPLE_RATE)
    }
}
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("microphone not found: {0}")]
    NoDevice(String),
    #[error("audio stream failed: {0}")]
    Stream(String),
    #[error("not recording")]
    NotRecording,
}
fn stream_error(e: impl std::fmt::Display) -> AudioError {
    AudioError::Stream(e.to_string())
}
fn host() -> Result<cpal::Host, AudioError> {
    #[cfg(target_os = "macos")]
    return Ok(cpal::default_host());
    #[cfg(target_os = "linux")]
    cpal::host_from_id(cpal::HostId::PulseAudio).map_err(stream_error)
}
fn id(device: &cpal::Device) -> Result<String, AudioError> {
    device.id().map(|id| id.to_string()).map_err(stream_error)
}
pub fn list_inputs() -> Result<Vec<InputDevice>, AudioError> {
    let host = host()?;
    let default = host.default_input_device().and_then(|d| id(&d).ok());
    let mut result = Vec::new();
    for device in host.input_devices().map_err(stream_error)? {
        let id = id(&device)?;
        let name = device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| id.clone());
        result.push(InputDevice {
            is_default: default.as_ref() == Some(&id),
            id,
            name,
        });
    }
    Ok(result)
}
struct Session {
    command: mpsc::Sender<bool>,
    thread: JoinHandle<Result<Clip, AudioError>>,
    active: Arc<AtomicBool>,
}
#[derive(Default)]
pub struct Recorder {
    session: Mutex<Option<Session>>,
}
impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }
    /// Levels run on the capture thread. Keep the handler short so it can also
    /// handle stop and cancel commands, and don't call back into this recorder.
    pub fn start(
        &self,
        device_id: Option<&str>,
        level: Box<dyn Fn(f32) + Send>,
    ) -> Result<(), AudioError> {
        let mut slot = self.session.lock().map_err(stream_error)?;
        if slot.is_some() {
            return Err(AudioError::Stream(
                "already recording; stop or cancel first".into(),
            ));
        }
        let requested = device_id.map(str::to_owned);
        let (command, receiver) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let active = Arc::new(AtomicBool::new(true));
        let flag = active.clone();
        let thread = thread::Builder::new()
            .name("delulu-audio".into())
            .spawn(move || {
                let result = capture(requested.as_deref(), level, receiver, ready_tx, &flag);
                flag.store(false, Ordering::Release);
                result
            })
            .map_err(stream_error)?;
        match ready_rx.recv() {
            Ok(Ok(())) => {
                *slot = Some(Session {
                    command,
                    thread,
                    active,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(e) => {
                let _ = thread.join();
                Err(stream_error(e))
            }
        }
    }
    pub fn stop(&self) -> Result<Clip, AudioError> {
        let mut slot = self.session.lock().map_err(stream_error)?;
        let session = slot.take().ok_or(AudioError::NotRecording)?;
        let _ = session.command.send(true);
        session
            .thread
            .join()
            .map_err(|_| AudioError::Stream("capture thread panicked".into()))?
    }
    pub fn cancel(&self) {
        if let Ok(mut slot) = self.session.lock() {
            if let Some(session) = slot.take() {
                let _ = session.command.send(false);
                let _ = session.thread.join();
            }
        }
    }
    pub fn is_recording(&self) -> bool {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.as_ref().map(|s| s.active.load(Ordering::Acquire)))
            .unwrap_or(false)
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn capture(
    requested: Option<&str>,
    level: Box<dyn Fn(f32) + Send>,
    receiver: mpsc::Receiver<bool>,
    ready: mpsc::SyncSender<Result<(), AudioError>>,
    active: &AtomicBool,
) -> Result<Clip, AudioError> {
    let (stream, input) = match open(requested, None) {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return Err(AudioError::Stream("capture failed to start".into()));
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(stream_error(e)));
        return Err(AudioError::Stream("capture failed to start".into()));
    }
    let _ = ready.send(Ok(()));
    record(&input, &level, receiver, active, || drop(stream))
}

// The stream owns the only samples callback (FnMut). During recording only
// that callback touches the raw samples. The control thread reads progress
// and completed meter windows through atomics, even while stopping.
struct Input {
    rate: u32,
    limit: usize,
    window: usize,
    samples: Mutex<Option<Samples>>,
    frames: AtomicUsize,
    levels: Box<[AtomicU32]>,
    failure: Mutex<Option<String>>,
}

#[derive(Default)]
struct Samples {
    mono: Vec<f32>,
    sum: f64,
    count: usize,
}

impl Input {
    fn new(rate: u32) -> Result<Self, AudioError> {
        let limit = (rate as usize)
            .checked_mul(MAX_SECONDS)
            .filter(|&n| n > 0)
            .ok_or_else(|| stream_error("invalid input sample rate"))?;
        Self::allocate(rate, limit)
    }
    fn allocate(rate: u32, limit: usize) -> Result<Self, AudioError> {
        let window = (rate as usize / 20).max(1);
        // Reserve address space for the five-minute limit without zeroing or
        // copying the entire recording on the hotkey path.
        let mut samples = Samples::default();
        samples
            .mono
            .try_reserve_exact(limit)
            .map_err(stream_error)?;
        // Do any lazy platform mutex initialization before the first callback.
        let samples = Mutex::new(Some(samples));
        drop(samples.lock().map_err(stream_error)?);
        Ok(Self {
            rate,
            limit,
            window,
            samples,
            frames: AtomicUsize::new(0),
            levels: (0..limit.div_ceil(window))
                .map(|_| AtomicU32::new(0))
                .collect(),
            failure: Mutex::new(None),
        })
    }

    fn push<T: SizedSample>(&self, data: &[T], channels: usize)
    where
        f32: FromSample<T>,
    {
        // Never wait. The only other lock acquisition is take() after stream
        // teardown. A late backend callback must not restart a finished clip.
        let Ok(mut slot) = self.samples.try_lock() else {
            return;
        };
        let Some(samples) = slot.as_mut() else { return };
        let remaining = self.limit - samples.mono.len();
        // Keep the channel dispatch and meter boundaries out of the sample loop.
        // The mono buffer was reserved up front. Never allocate in the callback.
        let mut frames = (data.len() / channels).min(remaining);
        let mut data = data;
        while frames > 0 {
            let count = if samples.mono.is_empty() {
                1
            } else {
                (self.window - samples.count).min(frames)
            };
            let (block, rest) = data.split_at(count * channels);
            data = rest;
            frames -= count;
            let start = samples.mono.len();
            match channels {
                1 => samples
                    .mono
                    .extend(block.iter().map(|s| s.to_sample::<f32>().clamp(-1.0, 1.0))),
                2 => samples
                    .mono
                    .extend(block.as_chunks::<2>().0.iter().map(|p| {
                        ((p[0].to_sample::<f32>() + p[1].to_sample::<f32>()) * 0.5).clamp(-1.0, 1.0)
                    })),
                _ => samples
                    .mono
                    .extend(block.chunks_exact(channels).map(|frame| {
                        (frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32)
                            .clamp(-1.0, 1.0)
                    })),
            }
            for &value in &samples.mono[start..] {
                samples.sum += f64::from(value) * f64::from(value);
            }
            samples.count += count;
            let len = samples.mono.len();
            // The very first frame lights up the meter immediately. Every
            // subsequent entry covers a full 50 ms, across callback boundaries.
            if len == 1 || samples.count == self.window {
                let rms = (samples.sum / samples.count as f64).sqrt() as f32;
                self.levels[(len - 1) / self.window]
                    .store(rms.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                samples.sum = 0.0;
                samples.count = 0;
            }
        }
        self.frames.store(samples.mono.len(), Ordering::Release);
    }

    fn deliver(&self, next: &mut usize, level: &dyn Fn(f32)) -> bool {
        // Each entry is written exactly once, before its frame count is published.
        let frames = self.frames.load(Ordering::Acquire);
        for entry in &self.levels[*next..frames.div_ceil(self.window)] {
            level(f32::from_bits(entry.load(Ordering::Relaxed)));
            *next += 1;
        }
        frames == self.limit
    }

    fn take(&self) -> Result<Vec<f32>, AudioError> {
        let samples = self.samples.lock().map_err(stream_error)?.take();
        samples.map(|s| s.mono).ok_or(AudioError::NotRecording)
    }

    fn error(&self, e: cpal::Error) {
        if matches!(
            e.kind(),
            cpal::ErrorKind::Xrun
                | cpal::ErrorKind::RealtimeDenied
                | cpal::ErrorKind::DeviceChanged
        ) {
            log::debug!("audio input: {e}");
            return;
        }
        if let Ok(mut failure) = self.failure.lock() {
            *failure = Some(e.to_string());
        }
    }
}

fn record(
    input: &Input,
    level: &dyn Fn(f32),
    receiver: mpsc::Receiver<bool>,
    active: &AtomicBool,
    close_stream: impl FnOnce(),
) -> Result<Clip, AudioError> {
    let mut next = 0;
    let cancelled = loop {
        match receiver.recv_timeout(POLL) {
            Ok(true) => {
                // Keep accepting device buffers containing the end of speech.
                let end = Instant::now() + STOP_TAIL;
                while Instant::now() < end {
                    input.deliver(&mut next, level);
                    thread::sleep(POLL.min(end.saturating_duration_since(Instant::now())));
                }
                break false;
            }
            Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => break true,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if input.deliver(&mut next, level)
                    || input.failure.lock().map_err(stream_error)?.is_some()
                {
                    break false;
                }
            }
        }
    };
    close_stream();
    // Synchronize with any in-flight writer before reading the last levels.
    let samples = input.take()?;
    active.store(false, Ordering::Release);
    if cancelled {
        return Err(AudioError::NotRecording);
    }
    input.deliver(&mut next, level);
    if let Some(error) = input.failure.lock().map_err(stream_error)?.take() {
        return Err(AudioError::Stream(error));
    }
    finish(samples, input.rate)
}

fn finish(samples: Vec<f32>, rate: u32) -> Result<Clip, AudioError> {
    // A native-rate clip is already in its final mono format.
    let samples = if rate == SAMPLE_RATE {
        samples
    } else {
        resample(&samples, rate)?
    };
    // Keep these as independent reductions. Mixing the ordered f64 sum
    // into the peak loop prevents vectorization of max on optimized builds.
    let rms = rms(&samples);
    let peak = samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
    Ok(Clip { samples, rms, peak })
}

fn open(
    requested: Option<&str>,
    live: Option<conversation::Sender>,
) -> Result<(cpal::Stream, Arc<Input>), AudioError> {
    let host = host()?;
    let device = match requested {
        Some(wanted) => host
            .input_devices()
            .map_err(stream_error)?
            .find(|d| id(d).is_ok_and(|id| id == wanted))
            .ok_or_else(|| AudioError::NoDevice(wanted.into()))?,
        None => host
            .default_input_device()
            .ok_or_else(|| AudioError::NoDevice("default".into()))?,
    };
    let config = device.default_input_config().map_err(stream_error)?;
    let rate = config.sample_rate();
    let frames = (rate / 50).max(1);
    let size = match config.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => frames.clamp(*min, *max),
        cpal::SupportedBufferSize::Unknown => frames,
    };
    let stream_config = cpal::StreamConfig {
        channels: config.channels(),
        sample_rate: rate,
        buffer_size: cpal::BufferSize::Fixed(size),
    };
    let input = Arc::new(if live.is_some() {
        Input::allocate(rate, 0)?
    } else {
        Input::new(rate)?
    });
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(&device, stream_config, &input, live),
        cpal::SampleFormat::I16 => build::<i16>(&device, stream_config, &input, live),
        cpal::SampleFormat::I32 => build::<i32>(&device, stream_config, &input, live),
        cpal::SampleFormat::U16 => build::<u16>(&device, stream_config, &input, live),
        cpal::SampleFormat::U8 => build::<u8>(&device, stream_config, &input, live),
        cpal::SampleFormat::I8 => build::<i8>(&device, stream_config, &input, live),
        cpal::SampleFormat::I24 => build::<cpal::I24>(&device, stream_config, &input, live),
        cpal::SampleFormat::F64 => build::<f64>(&device, stream_config, &input, live),
        format => {
            return Err(AudioError::Stream(format!(
                "unsupported sample format: {format}"
            )))
        }
    }
    .map_err(stream_error)?;
    Ok((stream, input))
}
fn build<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    input: &Arc<Input>,
    live: Option<conversation::Sender>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let samples = input.clone();
    let errors = input.clone();
    if let Some(tx) = live {
        let mut sink = conversation::Sink::new(tx, samples);
        return device.build_input_stream(
            config,
            move |data: &[T], _| sink.push(data, channels),
            move |e| errors.error(e),
            None,
        );
    }
    device.build_input_stream(
        config,
        move |data: &[T], _| samples.push(data, channels),
        move |e| errors.error(e),
        None,
    )
}
fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        0.0
    } else {
        (samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
            as f32
    }
}
fn resample(input: &[f32], rate: u32) -> Result<Vec<f32>, AudioError> {
    debug_assert_ne!(rate, SAMPLE_RATE);
    if input.is_empty() {
        return Ok(Vec::new());
    }
    const BLOCK: usize = 1024;
    let mut r = FftFixedIn::<f32>::new(rate as usize, SAMPLE_RATE as usize, BLOCK, 2, 1)
        .map_err(stream_error)?;
    let mut delay = r.output_delay();
    let wanted = (input.len() as u64 * u64::from(SAMPLE_RATE) / u64::from(rate)) as usize;
    let mut output = Vec::with_capacity(wanted);
    let mut scratch = r.output_buffer_allocate(true);
    let mut chunks = input.chunks(BLOCK);
    while output.len() < wanted {
        // Pad the partial last block, then feed silence until the FFT delay
        // has cleared. Keep only the original duration, including its tail.
        let chunk = chunks.next().unwrap_or_default();
        let mut padded;
        let block = if chunk.len() == BLOCK {
            chunk
        } else {
            padded = [0.0; BLOCK];
            padded[..chunk.len()].copy_from_slice(chunk);
            &padded
        };
        let (_, n) = r
            .process_into_buffer(&[block], &mut scratch, None)
            .map_err(stream_error)?;
        let skip = delay.min(n);
        delay -= skip;
        let count = (wanted - output.len()).min(n - skip);
        output.extend(
            scratch[0][skip..skip + count]
                .iter()
                .map(|s| s.clamp(-1.0, 1.0)),
        );
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
