//! Conversions from the shared crates' types to the wire types in `delulu-proto`.

use delulu_core::dictation::{self as fsm, Outcome};
use delulu_desktop::hotkey::HotkeyStatus;
use delulu_desktop::insert::InsertStatus;
use delulu_dictation::cleanup::CleanupStatus;
use delulu_proto::state::*;

pub fn phase(phase: fsm::Phase) -> DictationPhase {
    match phase {
        fsm::Phase::Idle => DictationPhase::Idle,
        fsm::Phase::Recording => DictationPhase::Recording,
        fsm::Phase::Transcribing => DictationPhase::Transcribing,
        fsm::Phase::Cleaning => DictationPhase::Cleaning,
        fsm::Phase::Inserting => DictationPhase::Inserting,
    }
}

pub fn delivery(delivery: fsm::Delivery) -> Delivery {
    match delivery {
        fsm::Delivery::Typed => Delivery::Typed,
        fsm::Delivery::Copied { reason } => Delivery::Copied { reason },
        fsm::Delivery::Skipped => Delivery::Skipped,
    }
}

/// How a dictation ended, with what History made of it.
pub fn outcome(
    outcome: Outcome,
    now: u64,
    history_id: Option<String>,
    history_error: Option<String>,
) -> DictationOutcome {
    match outcome {
        Outcome::Done {
            job,
            text,
            raw,
            delivery: how,
            cleanup_error,
        } => DictationOutcome::Done {
            job,
            at: now,
            text,
            raw,
            delivery: delivery(how),
            cleanup_error,
            history_id,
            history_error,
        },
        Outcome::NothingHeard { job } => DictationOutcome::NothingHeard { job, at: now },
        Outcome::Cancelled { job, during } => DictationOutcome::Cancelled {
            job,
            at: now,
            during: phase(during),
        },
        Outcome::Failed {
            job,
            during,
            error,
            text,
        } => DictationOutcome::Failed {
            job,
            at: now,
            during: phase(during),
            error,
            text,
        },
    }
}

pub fn history_entry(entry: delulu_store::HistoryEntry) -> HistoryEntry {
    HistoryEntry {
        id: entry.id,
        created_at: entry.created_at.max(0) as u64,
        text: entry.text,
        raw: entry.raw,
        topic: entry.topic,
        language: entry.language,
        model: entry.model,
        audio_ms: entry.audio_ms,
        stt_ms: entry.stt_ms,
        cleanup_ms: entry.cleanup_ms,
        total_ms: entry.total_ms,
    }
}

/// The settings shared with the window and other daemon clients.
pub fn settings(s: &delulu_store::Settings) -> Settings {
    use delulu_store::{InsertMode as StoreInsert, Theme as StoreTheme};
    Settings {
        version: s.version,
        microphone: s.microphone.clone(),
        start_at_login: s.start_at_login,
        language: s.language.clone(),
        languages: s.allowed_languages.clone(),
        smart_context: s.smart_context,
        insert: match s.insert {
            StoreInsert::ShiftInsert => InsertMode::ShiftInsert,
            StoreInsert::CtrlV => InsertMode::CtrlV,
            StoreInsert::CtrlShiftV => InsertMode::CtrlShiftV,
            StoreInsert::Off => InsertMode::Off,
        },
        restore_clipboard: false,
        cleanup: s.cleanup,
        theme: match s.theme {
            StoreTheme::System => Theme::System,
            StoreTheme::Light => Theme::Light,
            StoreTheme::Dark => Theme::Dark,
        },
        pill: s.overlay,
        sounds: false,
        show_radio: s.radio,
        show_voice: false,
        history_days: (s.history_retention_days > 0).then_some(s.history_retention_days),
        models: RoleModels {
            stt: s.model.clone(),
            cleanup: Some(s.cleanup_model.clone()),
            tts: None,
            music: None,
            chat: None,
        },
    }
}

/// Applies the protocol's settings to the store's, keeping what the protocol
/// does not carry (the version, the cleanup download consent).
pub fn apply_settings(from: &Settings, to: &mut delulu_store::Settings) {
    use delulu_store::{InsertMode as StoreInsert, Theme as StoreTheme};
    to.microphone = from.microphone.clone();
    to.start_at_login = from.start_at_login;
    to.model = from.models.stt.clone();
    to.language = from.language.clone();
    if !from.languages.is_empty() {
        to.allowed_languages = from.languages.clone();
    }
    to.insert = match from.insert {
        InsertMode::ShiftInsert => StoreInsert::ShiftInsert,
        InsertMode::CtrlV => StoreInsert::CtrlV,
        InsertMode::CtrlShiftV => StoreInsert::CtrlShiftV,
        InsertMode::Off => StoreInsert::Off,
    };
    to.theme = match from.theme {
        Theme::System => StoreTheme::System,
        Theme::Light => StoreTheme::Light,
        Theme::Dark => StoreTheme::Dark,
    };
    to.overlay = from.pill;
    to.cleanup = from.cleanup;
    // A client predating this choice can omit it. Never transfer download
    // consent from one file to another.
    if let Some(model) = from
        .models
        .cleanup
        .as_deref()
        .and_then(delulu_models::cleanup_model)
    {
        if to.cleanup_model != model.id {
            to.cleanup_model = model.id.into();
            to.cleanup_model_ok = false;
        }
    }
    to.smart_context = from.smart_context;
    to.radio = from.show_radio;
    to.history_retention_days = from.history_days.unwrap_or(0);
}

/// The shelves, the starter shelves not added yet, and how many terms reach
/// the cleanup prompt (it caps their count and length).
pub fn vocabulary(v: &delulu_store::Vocabulary) -> Vocabulary {
    let active = v.active_terms();
    Vocabulary {
        shelves: v
            .shelves
            .iter()
            .map(|shelf| Shelf {
                id: shelf.id.clone(),
                name: shelf.name.clone(),
                enabled: shelf.enabled,
                terms: shelf.terms.clone(),
            })
            .collect(),
        presets: v
            .available_presets()
            .into_iter()
            .map(|p| Preset {
                key: p.key.into(),
                name: p.name.into(),
                terms: p.terms.iter().map(|t| t.to_string()).collect(),
            })
            .collect(),
        active_terms: active.len() as u32,
        used_terms: delulu_cleanup::vocabulary_terms(&active).len() as u32,
        suggested: Vec::new(),
    }
}

pub fn cleanup_worker(status: &CleanupStatus) -> WorkerStatus {
    let state = match status.state {
        // "missing" with cleanup on: the window offers the download.
        "off" | "missing" => WorkerState::Off,
        "downloading" | "loading" => WorkerState::Loading,
        "ready" => WorkerState::Ready,
        _ => WorkerState::Error,
    };
    WorkerStatus {
        state,
        model: Some(status.model.into()),
        device: status.backend.clone(),
        error: status.error.clone(),
        progress: (status.state == "downloading").then_some(Progress {
            done_bytes: status.done_bytes,
            total_bytes: status.total_bytes,
        }),
    }
}

/// An empty trigger is how KDE answers once the first shortcut dialog was
/// cancelled: the shortcut exists without a key, and asking again shows no
/// dialog. Report it as not set, so the user is sent to the shortcut settings.
pub fn hotkey(status: HotkeyStatus) -> HotkeyState {
    let trigger = status.trigger.filter(|t| !t.trim().is_empty());
    if status.bound && trigger.is_none() {
        return HotkeyState {
            bound: false,
            trigger: None,
            error: Some(
                "The shortcut has no key. Set one for Delulu Talks in the desktop's shortcut settings."
                    .into(),
            ),
            problem: Some(HotkeyProblem::NotSet),
        };
    }
    let problem = (!status.bound).then_some(match status.error {
        Some(_) => HotkeyProblem::Unavailable,
        None => HotkeyProblem::NotSet,
    });
    HotkeyState {
        bound: status.bound,
        trigger,
        error: status.error,
        problem,
    }
}

pub fn insert(status: InsertStatus) -> InsertState {
    InsertState {
        ready: status.ready,
        error: status.error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_the_trip_through_the_protocol() {
        let mut original = delulu_store::Settings {
            microphone: Some("usb".into()),
            model: "small".into(),
            language: "nl".into(),
            allowed_languages: vec!["nl".into()],
            insert: delulu_store::InsertMode::CtrlShiftV,
            theme: delulu_store::Theme::Dark,
            overlay: false,
            cleanup: false,
            cleanup_model: delulu_models::GEMMA_4_E2B.id.into(),
            smart_context: false,
            cleanup_model_ok: true,
            radio: true,
            history_retention_days: 30,
            start_at_login: false,
            ..Default::default()
        };
        let mut back = delulu_store::Settings::default();
        apply_settings(&settings(&original), &mut back);
        // The protocol does not carry the consent flag; the daemon keeps its own.
        back.cleanup_model_ok = original.cleanup_model_ok;
        assert_eq!(back, original);
        original.history_retention_days = 0;
        apply_settings(&settings(&original), &mut back);
        assert_eq!(back.history_retention_days, 0, "0 keeps History forever");
    }

    #[test]
    fn an_empty_trigger_is_a_shortcut_without_a_key() {
        let state = hotkey(HotkeyStatus {
            bound: true,
            trigger: Some(String::new()),
            error: None,
        });
        assert!(!state.bound);
        assert_eq!(state.problem, Some(HotkeyProblem::NotSet));
        let state = hotkey(HotkeyStatus {
            bound: true,
            trigger: Some("Meta+Z".into()),
            error: None,
        });
        assert!(state.bound && state.problem.is_none());
        let state = hotkey(HotkeyStatus {
            bound: false,
            trigger: None,
            error: Some("portal gone".into()),
        });
        assert_eq!(state.problem, Some(HotkeyProblem::Unavailable));
    }
}
