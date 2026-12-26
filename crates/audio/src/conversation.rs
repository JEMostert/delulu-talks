//! Continuous capture. The real-time callback only downmixes into fixed-size
//! blocks. Detection, segmentation and resampling live on the capture thread.
use super::*;
use std::collections::VecDeque;
use webrtc_vad::{SampleRate, Vad, VadMode};

type Block = [f32; 480];
pub(super) type Sender = mpsc::SyncSender<Block>;
pub(super) struct Sink {
    tx: Sender,
    input: Arc<Input>,
    block: Block,
    used: usize,
}
impl Sink {
    pub(super) fn new(tx: Sender, input: Arc<Input>) -> Self {
        Self {
            tx,
            input,
            block: [0.; 480],
            used: 0,
        }
    }
    pub(super) fn push<T: SizedSample>(&mut self, data: &[T], channels: usize)
    where
        f32: FromSample<T>,
    {
        for frame in data.chunks_exact(channels) {
            self.block[self.used] =
                frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
            self.used += 1;
            if self.used == self.block.len() {
                // A missing block could change the meaning of a request.
                // Disconnect on overrun instead of delivering broken speech.
                if self.tx.try_send(self.block).is_err() {
                    if let Ok(mut e) = self.input.failure.try_lock() {
                        *e = Some("Audio overrun. Please restart listening.".into());
                    }
                    self.used = 0;
                    return;
                }
                self.used = 0;
            }
        }
    }
}

#[derive(Default)]
struct Segment {
    lead: VecDeque<Vec<f32>>,
    clip: Vec<f32>,
    voiced: usize,
    quiet: usize,
}

impl Segment {
    fn push(
        &mut self,
        frame: &[f32],
        speech: bool,
        pause: usize,
    ) -> Result<Option<Vec<f32>>, AudioError> {
        if self.clip.is_empty() {
            self.lead.push_back(frame.to_vec());
            if self.lead.len() > 16 {
                self.lead.pop_front();
            }
            if !speech {
                return Ok(None);
            }
            self.clip.extend(self.lead.drain(..).flatten());
        } else {
            self.clip.extend_from_slice(frame);
        }
        if speech {
            self.voiced += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        if self.clip.len() > frame.len() * 3000 {
            return Err(stream_error(
                "Please pause between thoughts. A minute of uninterrupted audio was discarded.",
            ));
        }
        if self.quiet < pause {
            return Ok(None);
        }
        let mut turn = std::mem::take(self);
        if turn.voiced < 10 {
            return Ok(None);
        }
        turn.clip
            .truncate(turn.clip.len() - (pause.saturating_sub(10)) * frame.len());
        Ok(Some(turn.clip))
    }
}

/// Called once per 20 ms.
pub enum Gate {
    Listen,
    Stop,
}

pub fn capture(
    requested: Option<&str>,
    pause_ms: u32,
    mut gate: impl FnMut(f32, bool) -> Gate,
    mut send: impl FnMut(Vec<f32>) -> bool,
) -> Result<(), AudioError> {
    let (tx, rx) = mpsc::sync_channel(128);
    let (stream, input) = open(requested, Some(tx))?;
    let rate = input.rate;
    stream.play().map_err(stream_error)?;
    let mut vad = Vad::new_with_rate_and_mode(SampleRate::Rate16kHz, VadMode::Aggressive);
    let mut segment = Segment::default();
    let n = (rate as usize / 50).max(1);
    let mut frame = Vec::with_capacity(n);
    let pause = pause_ms.clamp(600, 3000) as usize / 20;
    loop {
        if let Some(e) = input.failure.lock().map_err(stream_error)?.take() {
            return Err(stream_error(e));
        }
        let block = rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| stream_error("Microphone stopped responding."))?;
        for sample in block {
            frame.push(sample);
            if frame.len() != n {
                continue;
            }
            let level = rms(&frame);
            match gate(level, segment.voiced >= 4 && segment.quiet < pause) {
                Gate::Stop => return Ok(()),
                Gate::Listen => {
                    // Only the detector uses a low-cost 16 kHz copy. Recognition
                    // gets the original audio through the normal FFT resampler.
                    let pcm: [i16; 320] =
                        std::array::from_fn(|i| (frame[i * n / 320] * 32767.) as i16);
                    let speech = vad.is_voice_segment(&pcm).unwrap_or(false) && level > 0.002;
                    if let Some(samples) = segment.push(&frame, speech, pause)? {
                        if !send(finish(samples, rate)?.samples) {
                            return Ok(());
                        }
                    }
                }
            }
            frame.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_pauses_hold_a_thought_and_silence_never_submits() {
        let mut s = Segment::default();
        for voice in [false; 100]
            .into_iter()
            .chain([true; 3])
            .chain([false; 100])
            .chain([true; 15])
            .chain([false; 49])
            .chain([true; 20])
            .chain([false; 49])
        {
            assert!(s.push(&[1.], voice, 50).unwrap().is_none());
        }
        assert_eq!(
            s.push(&[1.], false, 50).unwrap().unwrap().len(),
            15 + 15 + 49 + 20 + 10
        );
        assert!(s.clip.is_empty());
    }
}
