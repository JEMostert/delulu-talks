//! Speech to text as the app and the daemon see it: the models, the language setting,
//! speech prompts and the transcript. The engines themselves (Whisper through
//! whisper.cpp, Parakeet Ultra and Cohere through transcribe.cpp) run in `delulu-engine stt`, a process
//! of its own (crates/engine), so this crate links no ggml.
use std::path::Path;

mod prompt;
pub use prompt::{flipped, Prompt};

/// The speech engines are rows of the shared model registry (`delulu-models`), which
/// also downloads them. Whisper runs on the GPU and follows the language setting and
/// context prompt; Parakeet Ultra runs on the GPU or the CPU and hears the language
/// itself. Cohere supports automatic detection or a single language hint.
pub use delulu_models::{Engine as EngineKind, Model as ModelInfo, ModelFile};

pub const DEFAULT_MODEL: &str = "large-v3-turbo-q5_0";

/// The speech-to-text models, in registry order.
pub fn models() -> Vec<&'static ModelInfo> {
    delulu_models::with_role(delulu_models::Role::Stt).collect()
}
pub fn model_info(id: &str) -> Option<&'static ModelInfo> {
    delulu_models::get(id).filter(|m| m.role == delulu_models::Role::Stt)
}
pub fn is_downloaded(dir: &Path, id: &str) -> bool {
    model_info(id).is_some_and(|m| m.installed(dir))
}
/// The retired model that `id` replaces, while its files are still in `dir`: a user
/// who had it selected now has `id` (see `delulu_store`) and must download it.
pub fn replaces_on_disk(dir: &Path, id: &str) -> Option<&'static delulu_models::Retired> {
    delulu_models::RETIRED
        .iter()
        .find(|r| r.replaced_by.id == id && dir.join(r.path).exists())
}
/// Removes what the retired models that `id` replaces left in `dir`, once `id` is in.
pub fn remove_replaced(dir: &Path, id: &str) {
    while let Some(retired) = replaces_on_disk(dir, id) {
        let path = dir.join(retired.path);
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = removed {
            eprintln!("models: could not remove {}: {e}", path.display());
            return;
        }
    }
}
/// True when the file is in `dir` at its expected size.
pub fn file_ready(dir: &Path, file: &ModelFile) -> bool {
    file.ready(dir)
}
/// Whisper's languages as (code, name), in its own order (whisper.cpp v1.8.3's table;
/// `delulu-engine`'s tests check it against the linked whisper.cpp).
pub fn languages() -> Vec<(&'static str, &'static str)> {
    LANGUAGES.to_vec()
}
const LANGUAGES: [(&str, &str); 100] = [
    ("en", "english"),
    ("zh", "chinese"),
    ("de", "german"),
    ("es", "spanish"),
    ("ru", "russian"),
    ("ko", "korean"),
    ("fr", "french"),
    ("ja", "japanese"),
    ("pt", "portuguese"),
    ("tr", "turkish"),
    ("pl", "polish"),
    ("ca", "catalan"),
    ("nl", "dutch"),
    ("ar", "arabic"),
    ("sv", "swedish"),
    ("it", "italian"),
    ("id", "indonesian"),
    ("hi", "hindi"),
    ("fi", "finnish"),
    ("vi", "vietnamese"),
    ("he", "hebrew"),
    ("uk", "ukrainian"),
    ("el", "greek"),
    ("ms", "malay"),
    ("cs", "czech"),
    ("ro", "romanian"),
    ("da", "danish"),
    ("hu", "hungarian"),
    ("ta", "tamil"),
    ("no", "norwegian"),
    ("th", "thai"),
    ("ur", "urdu"),
    ("hr", "croatian"),
    ("bg", "bulgarian"),
    ("lt", "lithuanian"),
    ("la", "latin"),
    ("mi", "maori"),
    ("ml", "malayalam"),
    ("cy", "welsh"),
    ("sk", "slovak"),
    ("te", "telugu"),
    ("fa", "persian"),
    ("lv", "latvian"),
    ("bn", "bengali"),
    ("sr", "serbian"),
    ("az", "azerbaijani"),
    ("sl", "slovenian"),
    ("kn", "kannada"),
    ("et", "estonian"),
    ("mk", "macedonian"),
    ("br", "breton"),
    ("eu", "basque"),
    ("is", "icelandic"),
    ("hy", "armenian"),
    ("ne", "nepali"),
    ("mn", "mongolian"),
    ("bs", "bosnian"),
    ("kk", "kazakh"),
    ("sq", "albanian"),
    ("sw", "swahili"),
    ("gl", "galician"),
    ("mr", "marathi"),
    ("pa", "punjabi"),
    ("si", "sinhala"),
    ("km", "khmer"),
    ("sn", "shona"),
    ("yo", "yoruba"),
    ("so", "somali"),
    ("af", "afrikaans"),
    ("oc", "occitan"),
    ("ka", "georgian"),
    ("be", "belarusian"),
    ("tg", "tajik"),
    ("sd", "sindhi"),
    ("gu", "gujarati"),
    ("am", "amharic"),
    ("yi", "yiddish"),
    ("lo", "lao"),
    ("uz", "uzbek"),
    ("fo", "faroese"),
    ("ht", "haitian creole"),
    ("ps", "pashto"),
    ("tk", "turkmen"),
    ("nn", "nynorsk"),
    ("mt", "maltese"),
    ("sa", "sanskrit"),
    ("lb", "luxembourgish"),
    ("my", "myanmar"),
    ("bo", "tibetan"),
    ("tl", "tagalog"),
    ("mg", "malagasy"),
    ("as", "assamese"),
    ("tt", "tatar"),
    ("haw", "hawaiian"),
    ("ln", "lingala"),
    ("ha", "hausa"),
    ("ba", "bashkir"),
    ("jw", "javanese"),
    ("su", "sundanese"),
    ("yue", "cantonese"),
];

/// What automatic detection chooses from when the stored set holds no Whisper language.
/// The settings store has the same default.
pub const DEFAULT_ALLOWED_LANGUAGES: [&str; 2] = ["nl", "en"];
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Language {
    /// Detect the language, choosing only among these codes.
    Auto(Vec<String>),
    Fixed(String),
}
impl Language {
    /// `allowed` applies only when `s` is "auto".
    pub fn from_setting(s: &str, allowed: &[String]) -> Self {
        if s == "auto" {
            Self::Auto(allowed.to_vec())
        } else {
            Self::Fixed(s.into())
        }
    }
}
#[derive(Debug, Clone)]
pub struct Transcript {
    pub text: String,
    pub language: String,
    pub audio_ms: u64,
    pub elapsed_ms: u64,
}

/// Parakeet v3's languages that whatlang knows (all but Maltese), by ISO 639-1 code.
const PARAKEET_LANGUAGES: [(whatlang::Lang, &str); 24] = {
    use whatlang::Lang::*;
    [
        (Bul, "bg"),
        (Hrv, "hr"),
        (Ces, "cs"),
        (Dan, "da"),
        (Nld, "nl"),
        (Eng, "en"),
        (Est, "et"),
        (Fin, "fi"),
        (Fra, "fr"),
        (Deu, "de"),
        (Ell, "el"),
        (Hun, "hu"),
        (Ita, "it"),
        (Lav, "lv"),
        (Lit, "lt"),
        (Pol, "pl"),
        (Por, "pt"),
        (Ron, "ro"),
        (Slk, "sk"),
        (Slv, "sl"),
        (Spa, "es"),
        (Swe, "sv"),
        (Rus, "ru"),
        (Ukr, "uk"),
    ]
};
/// Cohere auto mode accepts no allowlist and returns no language token.
/// Keep its text-based history and cleanup labels within the supported set.
const COHERE_LANGUAGES: [(whatlang::Lang, &str); 14] = {
    use whatlang::Lang::*;
    [
        (Eng, "en"),
        (Nld, "nl"),
        (Fra, "fr"),
        (Pol, "pl"),
        (Deu, "de"),
        (Cmn, "zh"),
        (Ita, "it"),
        (Jpn, "ja"),
        (Spa, "es"),
        (Kor, "ko"),
        (Por, "pt"),
        (Vie, "vi"),
        (Ell, "el"),
        (Ara, "ar"),
    ]
};

/// A fixed language saved for Whisper may not be available in Cohere.
/// Keep the saved setting intact and use auto mode in that case.
pub fn cohere_hint(language: &Language) -> Option<&str> {
    match language {
        Language::Fixed(code) if COHERE_LANGUAGES.iter().any(|(_, id)| code == id) => Some(code),
        _ => None,
    }
}

pub fn guess_cohere_language(text: &str) -> Option<&'static str> {
    guess_within(text, &COHERE_LANGUAGES)
}

/// Common short words that only one of Dutch and English uses ("is", "in", "we" and
/// "me" are in both). Trigram detection often confuses the two on a short phrase.
const DUTCH_WORDS: &[&str] = &[
    "de", "het", "een", "en", "ik", "je", "jij", "mijn", "niet", "wat", "van", "dat", "die", "met",
    "voor", "op", "naar", "kan", "kun", "wil", "moet", "zijn", "er", "maar", "ook", "dit", "deze",
    "hoe", "waar", "wel", "geen", "om", "te", "aan", "bij", "uit", "nog", "mij", "u", "uw",
    "jullie", "wij", "ze", "hij", "zij", "heb", "heeft", "hebben", "graag", "kunnen", "ga", "gaan",
    "mag", "wordt", "worden", "dan", "als", "ben", "bent",
];
const ENGLISH_WORDS: &[&str] = &[
    "the", "a", "an", "and", "to", "of", "are", "am", "my", "i", "you", "your", "can", "it",
    "that", "this", "what", "with", "for", "on", "not", "do", "does", "be", "have", "has",
    "please", "how", "at", "from", "was", "will", "would", "want", "need", "get", "there", "they",
    "our", "just", "then", "if", "or", "but", "no", "yes", "change",
];
/// Guess a text's language: Parakeet does not say which language it heard, and the
/// prompt keeps the previous sentence only in the clip's language. Another
/// language needs whatlang to be sure; Dutch versus English goes by common words, then
/// by whatlang choosing between just those two. None for text with no letters.
pub fn guess_language(text: &str) -> Option<&'static str> {
    guess_within(text, &PARAKEET_LANGUAGES)
}

fn guess_within(text: &str, languages: &[(whatlang::Lang, &'static str)]) -> Option<&'static str> {
    let code = |lang| {
        languages
            .iter()
            .find(|(l, _)| *l == lang)
            .map(|(_, code)| *code)
    };
    let guess = whatlang::Detector::with_allowlist(languages.iter().map(|(l, _)| *l).collect())
        .detect(text);
    if let Some(info) = &guess {
        if info.is_reliable() && !matches!(info.lang(), whatlang::Lang::Nld | whatlang::Lang::Eng) {
            return code(info.lang());
        }
    }
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let hits = |list: &[&str]| words.iter().filter(|w| list.contains(&w.as_str())).count();
    let (dutch, english) = (hits(DUTCH_WORDS), hits(ENGLISH_WORDS));
    if dutch != english {
        return Some(if dutch > english { "nl" } else { "en" });
    }
    // An unsure guess on a few words is often far off ("New loan." as Hungarian).
    match guess {
        Some(info) if info.is_reliable() => code(info.lang()),
        _ => whatlang::Detector::with_allowlist(vec![whatlang::Lang::Nld, whatlang::Lang::Eng])
            .detect(text)
            .and_then(|info| code(info.lang())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_model_is_a_whisper_model() {
        assert_eq!(
            model_info(DEFAULT_MODEL).unwrap().engine,
            EngineKind::Whisper
        );
        assert_eq!(models()[0].id, DEFAULT_MODEL);
    }
    #[test]
    fn a_replaced_model_is_found_on_disk_and_removed_once_its_replacement_is_in() {
        let dir = std::env::temp_dir().join(format!("delulu-stt-retired-{}", std::process::id()));
        let old = dir.join("parakeet-tdt-0.6b-v3-int8");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("encoder-model.int8.onnx"), b"x").unwrap();
        let ultra = delulu_models::PARAKEET_ULTRA.id;
        assert_eq!(
            replaces_on_disk(&dir, ultra).map(|r| r.label),
            Some("Parakeet TDT 0.6B v3")
        );
        assert!(replaces_on_disk(&dir, DEFAULT_MODEL).is_none());
        remove_replaced(&dir, ultra);
        assert!(!old.exists());
        assert!(replaces_on_disk(&dir, ultra).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn cohere_only_requests_supported_languages() {
        for (_, code) in COHERE_LANGUAGES {
            assert!(LANGUAGES.iter().any(|(id, _)| *id == code));
            assert_eq!(cohere_hint(&Language::Fixed(code.into())), Some(code));
        }
        assert_eq!(cohere_hint(&Language::Fixed("fi".into())), None);
        assert_eq!(cohere_hint(&Language::Auto(vec!["en".into()])), None);
        assert_eq!(guess_cohere_language("123!"), None);
        assert_eq!(
            guess_cohere_language("Kun je dit even nakijken?"),
            Some("nl")
        );
        assert_eq!(guess_cohere_language("Please check the file."), Some("en"));
        assert_eq!(
            guess_cohere_language("これは日本語の文章です。"),
            Some("ja")
        );
    }

    #[test]
    fn guesses_parakeet_language() {
        assert_eq!(guess_language("Blokkeer mijn kaart."), Some("nl"));
        assert_eq!(guess_language("Ik wil mijn saldo zien."), Some("nl"));
        assert_eq!(guess_language("Freeze my card."), Some("en"));
        assert_eq!(guess_language("Can I change my address?"), Some("en"));
        assert_eq!(guess_language("Can I get a new business loan?"), Some("en"));
        assert_eq!(guess_language("Kan ik geld storten?"), Some("nl"));
        assert_eq!(
            guess_language("Please move the meeting to Thursday at half past three."),
            Some("en")
        );
        assert_eq!(
            guess_language("Bitte verschieben Sie das Treffen auf Donnerstag um halb vier."),
            Some("de")
        );
        assert_eq!(guess_language("42"), None);
    }
}
