//! Optional CPU regressions for both Cohere Transcribe 2 Q8_0 models.
//! See README.md for the synthetic English clip.
use delulu_transcribe::{Cohere, Error};
use std::path::Path;

fn check_model(variable: &str, expected: &str) {
    let path = std::env::var_os(variable).unwrap();
    let pcm = std::fs::read(std::env::var_os("COHERE_TEST_PCM").unwrap()).unwrap();
    let (frames, rest) = pcm.as_chunks::<4>();
    assert!(rest.is_empty());
    let samples: Vec<_> = frames.iter().copied().map(f32::from_le_bytes).collect();
    let mut model = Cohere::load(Path::new(&path), false, 4).unwrap();
    assert_eq!(model.backend(), "CPU");
    assert!(!model.on_gpu());

    for language in ["en\0", "unsupported"] {
        assert!(matches!(
            model.transcribe(&samples, Some(language), || false),
            Err(Error::Run(_))
        ));
    }
    // Cancel partway through decoding, then reuse the same session.
    let mut polls = 0;
    let cancelled = model.transcribe(&samples, None, || {
        polls += 1;
        polls >= 4
    });
    assert_eq!(cancelled, Err(Error::Aborted));

    for language in [Some("en"), None] {
        let text = model.transcribe(&samples, language, || false).unwrap();
        assert_eq!(text, expected, "{variable} with language {language:?}");
    }
}

#[test]
#[ignore = "requires COHERE_MODEL and COHERE_TEST_PCM (see crates/transcribe/README.md)"]
fn transcribe_2() {
    check_model(
        "COHERE_MODEL",
        "The quick brown fox jumps over the lazy dog.",
    );
}

#[test]
#[ignore = "requires COHERE_NANO_MODEL and COHERE_TEST_PCM (see crates/transcribe/README.md)"]
fn transcribe_2_nano() {
    // Upstream v0.6.0 Nano hears "stumps" on this eSpeak NG recording.
    check_model(
        "COHERE_NANO_MODEL",
        "The quick brown fox stumps over the lazy dog.",
    );
}
