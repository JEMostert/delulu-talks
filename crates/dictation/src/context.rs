//! Dictation context: what the last dictation was about, carried to the next one.
//!
//! Cleanup names a topic; the next dictation gives Whisper the matching shelf's terms and
//! the last sentence as its prompt, so names come out right before cleanup runs. The
//! speech engine drops the sentence when it is in another language than the new clip
//! (see `delulu_stt::Prompt`). The context lives in memory only: it is empty after a
//! restart, and it expires after a quiet spell or when cleared from the tray.
use delulu_store::{Settings, Vocabulary};
use delulu_stt::Prompt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A quiet spell this long ends the context; the next dictation starts fresh.
pub const EXPIRE: Duration = Duration::from_secs(10 * 60);
/// Whisper reads at most about 224 prompt tokens; stay well under.
const MAX_PROMPT_TERMS: usize = 40;
const MAX_TERM_CHARS: usize = 300;
const MAX_SENTENCE_CHARS: usize = 200;

#[derive(Default)]
pub struct Context {
    inner: Mutex<Inner>,
}
#[derive(Default)]
struct Inner {
    topic: Option<String>,
    sentence: Option<String>,
    at: Option<Instant>,
    /// Bumped on every change, so a stale expiry timer does nothing.
    generation: u64,
}

impl Context {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn topic(&self) -> Option<String> {
        self.lock().topic.clone()
    }

    /// Parakeet can use the enabled shelves on the very first clip. It never
    /// sees the last sentence or needs a topic from cleanup.
    pub fn speech_prompt(
        &self,
        settings: &Settings,
        vocabulary: impl FnOnce() -> Vocabulary,
    ) -> Option<Prompt> {
        let engine = delulu_stt::model_info(&settings.model).map(|m| m.engine);
        // Cohere accepts a language hint only. Cleanup still uses the shelves.
        if engine == Some(delulu_stt::EngineKind::Cohere) {
            return None;
        }
        if engine == Some(delulu_stt::EngineKind::Parakeet) {
            // Use the same bounded list the vocabulary UI counts as in use.
            // Deduplicate *inside* the cap. active_terms() compares all pairs
            // across up to 6,400 terms, even though only the first 100 fit.
            let enabled: Vec<_> = vocabulary()
                .shelves
                .into_iter()
                .filter(|s| s.enabled)
                .flat_map(|s| s.terms)
                .collect();
            let vocabulary = delulu_cleanup::vocabulary_terms(&enabled);
            return (!vocabulary.is_empty()).then_some(Prompt {
                vocabulary,
                ..Prompt::default()
            });
        }
        if settings.smart_context {
            self.whisper_prompt(&vocabulary())
        } else {
            None
        }
    }

    /// The Whisper prompt for the next dictation, or None without a live context.
    pub fn whisper_prompt(&self, vocabulary: &Vocabulary) -> Option<Prompt> {
        let inner = self.lock();
        if inner.at.is_none_or(|at| at.elapsed() >= EXPIRE) {
            return None;
        }
        whisper_prompt(
            inner.topic.as_deref(),
            inner.sentence.as_deref(),
            vocabulary,
        )
    }

    /// Remember a finished dictation. Returns the generation for the expiry timer.
    pub fn remember(&self, topic: Option<String>, sentence: &str) -> u64 {
        let mut inner = self.lock();
        // A dictation without a topic (cleanup off or unsure) keeps the last one.
        if topic.is_some() {
            inner.topic = topic;
        }
        inner.sentence = Some(sentence.to_string()).filter(|s| !s.trim().is_empty());
        inner.at = Some(Instant::now());
        inner.generation += 1;
        inner.generation
    }

    /// Forget everything; true if there was something to forget.
    pub fn clear_if(&self, generation: Option<u64>) -> bool {
        let mut inner = self.lock();
        if generation.is_some_and(|g| g != inner.generation) {
            return false;
        }
        let had = inner.at.is_some();
        *inner = Inner {
            generation: inner.generation + 1,
            ..Inner::default()
        };
        had
    }
}

/// Topic words that point at a shelf whose name holds another word.
const ALIASES: &[(&str, &[&str])] = &[
    (
        "programming",
        &[
            "coding",
            "code",
            "software",
            "development",
            "it",
            "tech",
            "computers",
        ],
    ),
    ("gaming", &["games", "game", "esports", "discord"]),
    ("streaming", &["stream", "twitch"]),
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// True when a topic like "software development" belongs on a shelf like "Programming".
fn topic_matches(topic: &str, shelf: &str) -> bool {
    let shelf = words(shelf);
    words(topic).iter().any(|word| {
        shelf.contains(word)
            || ALIASES.iter().any(|(name, aliases)| {
                shelf.iter().any(|s| s == name) && aliases.contains(&word.as_str())
            })
    })
}

/// Terms of the enabled shelves matching the topic, and the last sentence: plain words,
/// never instructions, which Whisper reads as the text that came before.
pub fn whisper_prompt(
    topic: Option<&str>,
    sentence: Option<&str>,
    vocabulary: &Vocabulary,
) -> Option<Prompt> {
    let mut terms: Vec<&str> = Vec::new();
    let mut chars = 0;
    if let Some(topic) = topic {
        let shelf_terms = vocabulary
            .shelves
            .iter()
            .filter(|shelf| shelf.enabled && topic_matches(topic, &shelf.name))
            .flat_map(|shelf| &shelf.terms);
        for term in shelf_terms {
            chars += term.chars().count() + 2;
            if terms.len() == MAX_PROMPT_TERMS || chars > MAX_TERM_CHARS {
                break;
            }
            terms.push(term);
        }
    }
    let prompt = Prompt {
        vocabulary: vec![],
        terms: (!terms.is_empty()).then(|| format!("{}.", terms.join(", "))),
        sentence: sentence
            .map(|s| tail(s.trim(), MAX_SENTENCE_CHARS).to_string())
            .filter(|s| !s.is_empty()),
    };
    (prompt != Prompt::default()).then_some(prompt)
}

/// The last `max` characters of `text`, starting at a word.
fn tail(text: &str, max: usize) -> &str {
    let count = text.chars().count();
    if count <= max {
        return text;
    }
    let start = text.char_indices().nth(count - max).map_or(0, |(i, _)| i);
    let cut = &text[start..];
    cut.find(' ')
        .map_or(cut, |space| cut[space + 1..].trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use delulu_store::Shelf;

    fn shelf(name: &str, enabled: bool, terms: &[&str]) -> Shelf {
        Shelf {
            id: name.into(),
            name: name.into(),
            enabled,
            terms: terms.iter().map(|t| t.to_string()).collect(),
        }
    }

    fn vocabulary() -> Vocabulary {
        Vocabulary {
            version: 1,
            shelves: vec![
                shelf("Programming", true, &["T3 Code", "Tauri"]),
                shelf("Gaming & Discord", true, &["Valorant", "GG"]),
                shelf("Twitch & Streaming", false, &["OBS"]),
            ],
        }
    }

    #[test]
    fn parakeet_uses_enabled_phrases_independently_of_context_and_cleanup() {
        let context = Context::default();
        let mut settings = Settings {
            model: delulu_models::PARAKEET_ULTRA.id.into(),
            smart_context: false,
            cleanup: false,
            ..Settings::default()
        };
        let expected = Some(Prompt {
            vocabulary: ["T3 Code", "Tauri", "Valorant", "GG"]
                .map(String::from)
                .into(),
            ..Prompt::default()
        });
        assert_eq!(context.speech_prompt(&settings, vocabulary), expected);
        settings.smart_context = true;
        context.remember(Some("gaming".into()), "This stays out of Parakeet.");
        assert_eq!(context.speech_prompt(&settings, vocabulary), expected);
        assert_eq!(context.speech_prompt(&settings, Vocabulary::default), None);

        settings.model = delulu_stt::DEFAULT_MODEL.into();
        assert_eq!(
            context.speech_prompt(&settings, vocabulary),
            prompt(Some("Valorant, GG."), Some("This stays out of Parakeet."))
        );
        settings.smart_context = false;
        assert_eq!(context.speech_prompt(&settings, vocabulary), None);
    }

    #[test]
    fn cohere_does_not_read_shelves_or_previous_text_for_recognition() {
        let context = Context::default();
        context.remember(Some("gaming".into()), "This stays out of Cohere.");
        for model in [&delulu_models::COHERE_2, &delulu_models::COHERE_NANO] {
            let settings = Settings {
                model: model.id.into(),
                smart_context: true,
                ..Settings::default()
            };
            assert_eq!(
                context.speech_prompt(&settings, || panic!("unused vocabulary")),
                None
            );
        }
    }

    #[test]
    fn parakeet_caps_and_deduplicates_before_sending_to_the_worker() {
        let settings = Settings {
            model: delulu_models::PARAKEET_ULTRA.id.into(),
            ..Settings::default()
        };
        let mut v = vocabulary();
        v.shelves[1].terms.insert(0, "TAURI".into());
        v.shelves[1]
            .terms
            .extend((0..200).map(|i| format!("name{i}")));
        let hints = Context::default().speech_prompt(&settings, || v).unwrap();
        assert_eq!(hints.vocabulary.len(), delulu_cleanup::MAX_VOCAB_TERMS);
        assert_eq!(
            hints.vocabulary[..4],
            ["T3 Code", "Tauri", "Valorant", "GG"]
        );
    }

    #[test]
    fn topics_find_their_shelf() {
        assert!(topic_matches("programming", "Programming"));
        assert!(topic_matches("software development", "Programming"));
        assert!(topic_matches("gaming", "Gaming & Discord"));
        assert!(topic_matches("discord", "Gaming & Discord"));
        assert!(topic_matches("streaming", "Twitch & Streaming"));
        assert!(!topic_matches("finance", "Programming"));
        assert!(!topic_matches("everyday", "Gaming & Discord"));
    }

    fn prompt(terms: Option<&str>, sentence: Option<&str>) -> Option<Prompt> {
        Some(Prompt {
            vocabulary: vec![],
            terms: terms.map(String::from),
            sentence: sentence.map(String::from),
        })
    }

    #[test]
    fn prompt_is_shelf_terms_and_last_sentence() {
        let v = vocabulary();
        assert_eq!(
            whisper_prompt(Some("programming"), Some("Fix the merge conflict."), &v),
            prompt(Some("T3 Code, Tauri."), Some("Fix the merge conflict."))
        );
        // No matching shelf: just the sentence. A disabled shelf never counts.
        assert_eq!(
            whisper_prompt(Some("streaming"), Some("Going live."), &v),
            prompt(None, Some("Going live."))
        );
        assert_eq!(
            whisper_prompt(Some("gaming"), None, &v),
            prompt(Some("Valorant, GG."), None)
        );
        assert_eq!(whisper_prompt(None, None, &v), None);
        assert_eq!(whisper_prompt(Some("finance"), Some("  "), &v), None);
    }

    #[test]
    fn long_sentences_keep_their_end_from_a_word() {
        let long = format!("{} the end of it", "word ".repeat(60));
        let prompt = whisper_prompt(None, Some(&long), &Vocabulary::default()).unwrap();
        let sentence = prompt.sentence.unwrap();
        assert!(sentence.chars().count() <= MAX_SENTENCE_CHARS);
        assert!(sentence.ends_with("the end of it"));
        assert!(sentence.starts_with("word"));
    }

    #[test]
    fn context_keeps_topic_expires_and_clears() {
        let context = Context::default();
        let v = vocabulary();
        assert_eq!(context.whisper_prompt(&v), None, "empty after a restart");
        let first = context.remember(Some("programming".into()), "Open T3 Code.");
        assert_eq!(
            context.whisper_prompt(&v),
            prompt(Some("T3 Code, Tauri."), Some("Open T3 Code."))
        );
        // A dictation without a topic keeps the topic, with the new sentence.
        let second = context.remember(None, "And run the tests.");
        assert_eq!(context.topic().as_deref(), Some("programming"));
        // The first dictation's timer is stale and does nothing.
        assert!(!context.clear_if(Some(first)));
        assert!(context.clear_if(Some(second)));
        assert_eq!(context.topic(), None);
        assert_eq!(context.whisper_prompt(&v), None);
        // Expired contexts give no prompt even before the timer fires.
        context.remember(Some("gaming".into()), "GG.");
        context.lock().at = Some(Instant::now() - EXPIRE);
        assert_eq!(context.whisper_prompt(&v), None);
    }
}
