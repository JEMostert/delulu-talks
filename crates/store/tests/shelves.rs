use delulu_store::{Vocabulary, MAX_SHELF_TERMS, MAX_SHELVES};
use std::time::Instant;

#[test]
#[ignore = "manual CPU benchmark for all enabled shelves"]
fn full_vocabulary() {
    let mut vocabulary = Vocabulary::default();
    for index in 0..MAX_SHELVES {
        vocabulary.add_shelf(&format!("Shelf {index}")).unwrap();
        vocabulary.shelves[index].terms = (0..MAX_SHELF_TERMS)
            .map(|term| format!("Name {index}-{term}"))
            .collect();
    }
    let mut timings = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        let terms = std::hint::black_box(&vocabulary).active_terms();
        timings.push(start.elapsed());
        assert_eq!(terms.len(), MAX_SHELVES * MAX_SHELF_TERMS);
    }
    timings.sort();
    eprintln!("full vocabulary median {:?}", timings[timings.len() / 2]);
}
