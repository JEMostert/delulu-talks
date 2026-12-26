use super::*;
use std::sync::Barrier;

#[test]
fn synthetic_stereo_sine() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Recorder>();

    let input = Input::new(48_000).unwrap();
    let stereo: Vec<f32> = (0..48_000)
        .flat_map(|i| {
            let x = (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin();
            [x, x * 0.5]
        })
        .collect();
    for chunk in stereo.chunks(958) {
        input.push(chunk, 2);
    }
    let out = resample(&input.take().unwrap(), input.rate).unwrap();
    assert_eq!(out.len(), 16_000);
    assert!((rms(&out) - 0.75 / 2.0_f32.sqrt()).abs() < 0.01);
}

#[test]
fn first_frame_then_complete_rms_windows_across_callbacks() {
    let input = Input::new(80).unwrap(); // four frames per window
    let mut next = 0;
    let (tx, rx) = mpsc::channel();
    let level = |value| tx.send(value).unwrap();
    input.push(&[0_i16, -16_384, i16::MIN, i16::MIN, 123], 2);
    input.deliver(&mut next, &level);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0.25]);
    input.push(&[2.0_f32, 2.0, -2.0, 2.0], 2);
    input.deliver(&mut next, &level);
    assert!(rx.try_recv().is_err());
    input.push(&[128_u8, 64, 64, 64, 64, 0], 1);
    input.deliver(&mut next, &level);
    input.deliver(&mut next, &level);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0.5_f32.sqrt(), 0.5]);
    assert_eq!(
        input.take().unwrap(),
        [-0.25, -1.0, 1.0, 0.0, 0.0, -0.5, -0.5, -0.5, -0.5, -1.0]
    );
}

#[test]
fn five_minutes_is_a_hard_limit_without_buffer_growth() {
    let input = Input::new(SAMPLE_RATE).unwrap();
    let limit = 300 * SAMPLE_RATE as usize;
    let (ptr, capacity) = {
        let slot = input.samples.lock().unwrap();
        let mono = &slot.as_ref().unwrap().mono;
        (mono.as_ptr(), mono.capacity())
    };
    assert!(capacity >= limit);
    let block = [0.25_f32; 4096];
    for _ in 0..limit.div_ceil(block.len()) {
        input.push(&block, 1);
    }
    input.push(&[1.0_f32], 1);
    let mut next = 0;
    assert!(input.deliver(&mut next, &|v| assert_eq!(v, 0.25)));
    assert_eq!(next, 6000);
    let mono = input.take().unwrap();
    assert_eq!((mono.as_ptr(), mono.capacity()), (ptr, capacity));
    assert_eq!(mono.len(), limit);
    assert_eq!(mono.last(), Some(&0.25));
}

// The original batch resampler is the reference for duration, delay compensation
// and samples at the end of partial blocks.
fn batch(input: &[f32], rate: u32) -> Vec<f32> {
    let mut r = FftFixedIn::<f32>::new(rate as usize, SAMPLE_RATE as usize, 1024, 2, 1).unwrap();
    let delay = r.output_delay();
    let wanted = input.len() * SAMPLE_RATE as usize / rate as usize;
    let mut out = Vec::new();
    for chunk in input.chunks(1024) {
        let mut block = [0.0; 1024];
        block[..chunk.len()].copy_from_slice(chunk);
        out.extend(r.process(&[block], None).unwrap().remove(0));
    }
    while out.len() < wanted + delay {
        out.extend(r.process(&[[0.0; 1024]], None).unwrap().remove(0));
    }
    out[delay..delay + wanted]
        .iter()
        .map(|s| s.clamp(-1.0, 1.0))
        .collect()
}

#[test]
fn resampler_preserves_short_clips_and_last_syllable() {
    assert!(resample(&[], 48_000).unwrap().is_empty());
    let native = vec![0.125_f32, -0.75];
    let ptr = native.as_ptr();
    let clip = finish(native, SAMPLE_RATE).unwrap();
    assert_eq!(clip.samples.as_ptr(), ptr);
    assert_eq!(clip.samples, [0.125, -0.75]);
    assert_eq!(clip.rms, rms(&clip.samples));
    assert_eq!(clip.peak, 0.75);
    let empty = finish(vec![], SAMPLE_RATE).unwrap();
    assert_eq!((empty.rms, empty.peak), (0.0, 0.0));
    for rate in [8_000, 44_100, 48_000, 96_000] {
        for len in [1, 23, 1023, 1024, 1025, 12_789] {
            let mut input = vec![0.0; len];
            for (i, sample) in input.iter_mut().rev().take(500).enumerate() {
                *sample = 0.8 * (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).cos();
            }
            let out = resample(&input, rate).unwrap();
            let expected = batch(&input, rate);
            assert_eq!(out.len(), expected.len());
            assert!(
                out == expected,
                "different output at {rate} Hz, {len} samples"
            );
            if len > 1024 {
                assert!(rms(&out[out.len() - 64..]) > 0.4);
            }
        }
    }
}

#[test]
fn stop_waits_for_tail_and_includes_final_buffer_exactly_once() {
    let input = Input::new(SAMPLE_RATE).unwrap();
    let active = AtomicBool::new(true);
    let (command, receiver) = mpsc::channel();
    let (levels, rx) = mpsc::channel();
    input.push(&[-0.5_f32], 1);
    command.send(true).unwrap();
    let start = Instant::now();
    let clip = record(
        &input,
        &|v| levels.send(v).unwrap(),
        receiver,
        &active,
        || {
            // Simulate a last buffer delivered as the backend closes.
            assert!(start.elapsed() >= Duration::from_millis(100));
            input.push(&[0.75_f32; 800], 1);
        },
    )
    .unwrap();
    assert!(!active.load(Ordering::Acquire));
    input.push(&[1.0_f32], 1);
    assert_eq!(input.frames.load(Ordering::Acquire), 801);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0.5, 0.75]);
    assert_eq!(clip.samples.len(), 801);
    assert_eq!(clip.samples[0], -0.5);
    assert_eq!(&clip.samples[1..], &[0.75; 800]);
    assert_eq!(clip.peak, 0.75);
    assert_eq!(clip.rms, rms(&clip.samples));
}

#[test]
fn blocked_meter_does_not_block_samples_and_cancel_discards_pending_levels() {
    let input = Arc::new(Input::new(SAMPLE_RATE).unwrap());
    let worker_input = input.clone();
    let (command, receiver) = mpsc::channel();
    let (entered, wait) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    let meter = move |level| {
        entered.send((thread::current().id(), level)).unwrap();
        proceed.recv_timeout(Duration::from_secs(5)).unwrap();
    };
    let worker = thread::spawn(move || {
        record(
            &worker_input,
            &meter,
            receiver,
            &AtomicBool::new(true),
            || {},
        )
    });
    input.push(&[0.25_f32], 1);
    assert_eq!(
        wait.recv_timeout(Duration::from_secs(5)).unwrap(),
        (worker.thread().id(), 0.25)
    );
    input.push(&[-0.5_f32; 1600], 1);
    assert_eq!(input.frames.load(Ordering::Acquire), 1601);
    command.send(false).unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        worker.join().unwrap(),
        Err(AudioError::NotRecording)
    ));
    assert!(wait.try_recv().is_err());
}

#[test]
fn stream_failure_during_stop_wins_over_collected_samples() {
    let input = Input::new(SAMPLE_RATE).unwrap();
    for kind in [
        cpal::ErrorKind::Xrun,
        cpal::ErrorKind::RealtimeDenied,
        cpal::ErrorKind::DeviceChanged,
    ] {
        input.error(cpal::Error::new(kind));
    }
    assert!(input.failure.lock().unwrap().is_none());
    let (command, receiver) = mpsc::channel();
    let error = cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable);
    let expected = error.to_string();
    input.push(&[1.0_f32], 1);
    command.send(true).unwrap();
    let result = record(&input, &|_| {}, receiver, &AtomicBool::new(true), || {
        input.error(error)
    });
    assert!(matches!(result, Err(AudioError::Stream(e)) if e == expected));
}

#[test]
fn racing_stop_and_cancel_consume_only_one_session() {
    let (command, receiver) = mpsc::channel();
    let active = Arc::new(AtomicBool::new(true));
    let flag = active.clone();
    let thread = thread::spawn(move || {
        let input = Input::new(SAMPLE_RATE).unwrap();
        input.push(&[0.25_f32], 1);
        record(&input, &|_| {}, receiver, &flag, || {})
    });
    let recorder = Recorder::new();
    *recorder.session.lock().unwrap() = Some(Session {
        command,
        thread,
        active,
    });
    assert!(recorder.is_recording());
    assert!(matches!(
        recorder.start(None, Box::new(|_| {})),
        Err(AudioError::Stream(_))
    ));
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            recorder.cancel();
        });
        start.wait();
        match recorder.stop() {
            Ok(clip) => assert_eq!(clip.samples, [0.25]),
            Err(AudioError::NotRecording) => (),
            Err(e) => panic!("{e}"),
        }
    });
    assert!(!recorder.is_recording());
    assert!(matches!(recorder.stop(), Err(AudioError::NotRecording)));
}

#[test]
fn callback_racing_handoff_never_waits_or_reopens_the_clip() {
    let input = Input::new(SAMPLE_RATE).unwrap();
    input.push(&[0.5_f32], 1);
    // Pause take() between removing the samples and releasing its guard.
    let mut slot = input.samples.lock().unwrap();
    let clip = slot.take().unwrap();
    let (done, received) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            input.push(&[1.0_f32; 800], 1);
            done.send(()).unwrap();
        });
        let result = received.recv_timeout(Duration::from_secs(5));
        drop(slot);
        result.expect("samples callback waited for the handoff lock");
    });
    input.push(&[1.0_f32; 800], 1);
    assert_eq!(clip.mono, [0.5]);
    assert_eq!(input.frames.load(Ordering::Acquire), 1);
    assert!(matches!(input.take(), Err(AudioError::NotRecording)));
}

/// Synthetic CPU timings, no hardware or 100 ms stop tail. Run with
/// cargo test --release -p delulu-audio --lib clip_cost -- --ignored --nocapture
#[test]
#[ignore = "manual CPU benchmark"]
fn clip_cost() {
    use std::hint::black_box;

    const SECONDS: usize = 30;
    for (rate, channels) in [(16_000, 1), (48_000, 2), (44_100, 2)] {
        let block: Vec<f32> = (0..rate / 50 * channels)
            .map(|n| (n % 97) as f32 / 47.0 - 1.0)
            .collect();
        let mut push = Vec::new();
        let mut stop = Vec::new();
        for _ in 0..21 {
            let input = Input::new(rate as u32).unwrap();
            let start = Instant::now();
            for _ in 0..(50 * SECONDS) {
                input.push(black_box(&block), black_box(channels));
            }
            push.push(start.elapsed());
            let start = Instant::now();
            let clip = finish(input.take().unwrap(), input.rate).unwrap();
            stop.push(start.elapsed());
            assert_eq!(
                black_box(clip).samples.len(),
                SECONDS * SAMPLE_RATE as usize
            );
        }
        push.sort();
        stop.sort();
        eprintln!(
            "{rate} Hz × {channels}, {SECONDS} s, median of 21: callback total {:?}, finalize {:?}",
            push[10], stop[10]
        );
    }
}

#[test]
fn callback_blocks_match_framewise_conversion_and_metering() {
    for channels in [1, 2, 3, 6] {
        let input = Input::new(44_100).unwrap();
        let data = (0..20_009 * channels)
            .map(|n| (n % 103) as f32 / 41.0 - 1.2)
            .collect::<Vec<_>>();
        let mut reference = Vec::new();
        for block in data.chunks(1999) {
            input.push(block, channels);
            reference.extend(block.chunks_exact(channels).map(|samples| {
                (samples.iter().copied().sum::<f32>() / channels as f32).clamp(-1.0, 1.0)
            }));
        }
        let (sender, receiver) = mpsc::channel();
        input.deliver(&mut 0, &|v| sender.send(v).unwrap());
        let levels: Vec<_> = std::iter::once(reference[0].abs())
            .chain(reference[1..].chunks_exact(input.window).map(rms))
            .collect();
        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), levels);
        assert_eq!(input.take().unwrap(), reference);
    }
}
