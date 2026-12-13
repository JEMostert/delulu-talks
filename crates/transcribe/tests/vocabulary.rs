//! Optional CPU regression against the registry's Ultra Q8_0 and the synthetic
//! PostgreSQL clip in README.md. Reuse one session to catch stale phrase boosts.
use delulu_transcribe::Ultra;
use std::path::Path;

#[test]
#[ignore = "requires PARAKEET_ULTRA_MODEL and PARAKEET_ULTRA_TEST_PCM (see crates/transcribe/README.md)"]
fn native_phrase_boost_is_per_clip() {
    let path = std::env::var_os("PARAKEET_ULTRA_MODEL").unwrap();
    let pcm = std::fs::read(std::env::var_os("PARAKEET_ULTRA_TEST_PCM").unwrap()).unwrap();
    let (frames, rest) = pcm.as_chunks::<4>();
    assert!(rest.is_empty());
    let samples: Vec<_> = frames.iter().copied().map(f32::from_le_bytes).collect();
    let mut model = Ultra::load(Path::new(&path), false, 4).unwrap();
    let mut decode = |terms: &[String]| model.transcribe(&samples, terms, || false).unwrap();
    let baseline = decode(&[]);
    assert_eq!(baseline, "We use Postgres QL and Kubernetes at work.");
    let boosted = decode(&["PostgreSQL".into()]);
    assert_eq!(boosted, "We use PostgreSQL and Kubernetes at work.");
    assert_eq!(decode(&["unrelated".into()]), baseline);
    assert_eq!(decode(&[]), baseline);
}
