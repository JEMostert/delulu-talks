//! Conservative checks for edits that can turn an instruction into its opposite.
//! Rejecting an edit only costs punctuation. The original transcript is still delivered.

/// Compare negations in order, allowing punctuation, contractions and the two
/// self-correction cues used in our prompt. A bare "no" or "nee" is significant.
fn negatives(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase().replace('’', "'");
    let mut words = lower
        .split(|c: char| !c.is_alphabetic() && c != '\'')
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty())
        .peekable();
    let mut found = Vec::new();
    while let Some(word) = words.next() {
        let marker = match word {
            "no" | "nee" if matches!(words.peek(), Some(&"sorry" | &"wacht")) => continue,
            "no" => "no",
            "nee" => "nee",
            "not" | "cannot" => "not",
            w if w.ends_with("n't") => "not",
            "never" => "never",
            "without" => "without",
            "nothing" => "nothing",
            "nobody" => "nobody",
            "niet" => "niet",
            "geen" => "geen",
            "nooit" => "nooit",
            "zonder" => "zonder",
            "niets" => "niets",
            "niemand" => "niemand",
            _ => continue,
        };
        found.push(marker);
    }
    found
}

// A spoken name can legitimately turn into T3, so compare explicit numeric
// values, not every digit in every word. Keep punctuation *inside* the value.
fn numbers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && !".,:+-/%".contains(c))
        .map(|s| s.trim_matches(['.', ',', ':']))
        .filter(|s| {
            let value = s.strip_prefix(['v', 'V']).unwrap_or(s);
            value.contains(|c: char| c.is_ascii_digit()) && !value.contains(char::is_alphabetic)
        })
}

// Keep literal paths and option names case-sensitive. Check in order so that
// exchanging source and destination also falls back to the original.
fn literals(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .map(|s| s.trim_matches(|c| ".,;:!?()`'\"“”".contains(c)))
        .filter(|s| {
            s.starts_with("--") && s.len() > 2
                || s.len() > 1 && s.contains('/')
                || s.contains('_')
                || s.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty() && !ext.is_empty() && ext.chars().all(char::is_alphabetic)
                })
        })
}

pub(super) fn plausible(input: &str, output: &str) -> bool {
    if input == output {
        return true;
    }
    let before = input.split_whitespace().count();
    if before >= 12 && output.split_whitespace().count() * 2 < before {
        return false;
    }
    negatives(input) == negatives(output)
        && numbers(input).eq(numbers(output))
        && literals(input).eq(literals(output))
}

#[cfg(test)]
mod tests {
    use crate::sanitize;

    #[test]
    fn rejects_lost_or_invented_negation() {
        for (raw, edited) in [
            ("Don't push that yet", "Push that yet."),
            ("we can’t do it", "We can do it."),
            ("nee zet het niet live", "Nee, zet het live."),
            ("we hebben geen tijd", "We hebben tijd."),
            ("never publish it", "Publish it."),
            ("merge it", "Don't merge it."),
            ("no", "Yes."),
        ] {
            assert_eq!(sanitize(raw, edited, false), None, "{raw}");
        }
    }

    #[test]
    fn rejects_changed_literals_and_large_omissions() {
        for (raw, edited) in [
            ("test v1.8.0", "Test v1.9.0."),
            ("at 12:15 on 5/3", "At 12:50 on 5/3."),
            ("pay 1,250", "Pay 1250."),
            ("set it to -2", "Set it to 2."),
            ("edit src/main.rs", "Edit src/lib.rs."),
            ("copy a.rs to b.rs", "Copy b.rs to a.rs."),
            ("run cargo test --workspace", "Run cargo test."),
            ("change the item_count", "Change the item count."),
            (
                "please look at the first page and then explain every change you made",
                "Please look.",
            ),
        ] {
            assert_eq!(sanitize(raw, edited, false), None, "{raw}");
        }
    }

    #[test]
    fn allows_corrections_and_unchanged_technical_text() {
        for (raw, edited) in [
            ("Monday no sorry Tuesday", "Tuesday."),
            ("maandag nee wacht dinsdag", "Dinsdag."),
            ("do not push it", "Don’t push it."),
            ("eh test v1.8.0", "Test v1.8.0."),
            ("edit src/main.rs now", "Edit `src/main.rs` now."),
            ("open tee three code", "Open T3 Code."),
        ] {
            assert_eq!(
                sanitize(raw, edited, false).as_deref(),
                Some(edited),
                "{raw}"
            );
        }
    }
}
