//! Transcript cleanup in the app: the shared [`Supervisor`] over the app's settings,
//! plus its commands. Every miss falls back to the raw Whisper text; dictation never
//! waits for cleanup.
use super::*;
use delulu_dictation::cleanup::GenerateError;
pub(crate) use delulu_dictation::cleanup::{Cleaned, CleanupStatus, Supervisor, Want};

/// The supervisor publishes before the app exists; status changes go to the window
/// once `setup` has stored the handle here.
pub(crate) type AppSlot = Arc<std::sync::OnceLock<tauri::AppHandle>>;

pub(crate) fn supervisor(store: &Arc<Store>, slot: AppSlot) -> Arc<Supervisor> {
    let vocabulary = Arc::clone(store);
    Supervisor::new(
        Want::from_store(store),
        store.models_dir(),
        Box::new(move |status| {
            if let Some(app) = slot.get() {
                if status.state == "ready" && app.state::<Shell>().store.settings().radio {
                    radio::models_changed(app);
                }
                let _ = app.emit("cleanup-status", status);
            }
        }),
        Box::new(move || vocabulary.vocabulary().active_terms()),
    )
}

fn want(s: &Shell) -> Want {
    let mut want = Want::from_store(&s.store);
    // Delulu FM's writer uses the same helper while the station is on air.
    want.enabled |= s.radio_writer.load(Ordering::SeqCst);
    want
}
/// Bring the helper and download in line with the settings.
pub(crate) fn sync(app: &tauri::AppHandle) {
    let s = app.state::<Shell>();
    s.cleanup.sync(want(&s));
}
/// `start_cleanup`: load the helper, or download the model first.
pub(crate) fn start(app: &tauri::AppHandle) {
    let s = app.state::<Shell>();
    s.cleanup.start(want(&s));
}
pub(crate) fn cancel_download(app: &tauri::AppHandle) {
    app.state::<Shell>().cleanup.cancel_download();
}
/// Called before Whisper loads a model; cleanup waits until it has settled.
pub(crate) fn whisper_loading(app: &tauri::AppHandle) {
    app.state::<Shell>().cleanup.whisper_loading();
}
/// Blocks until no cleanup helper process is alive (or `timeout` passes), so Whisper
/// never competes with a retired helper for GPU memory. Call it off the main thread.
pub(crate) fn wait_released(app: &tauri::AppHandle, timeout: Duration) {
    app.state::<Shell>().cleanup.wait_released(timeout);
}
/// Called when Whisper finished loading or failed.
pub(crate) fn whisper_settled(app: &tauri::AppHandle) {
    let s = app.state::<Shell>();
    s.cleanup.whisper_settled(want(&s));
}

/// Clean one transcript if the helper is ready right now; never waits for it.
pub(crate) async fn clean(app: &tauri::AppHandle, language: &str, raw: String) -> Cleaned {
    let s = app.state::<Shell>();
    let enabled = s.store.settings().cleanup;
    s.cleanup
        .clean(enabled, language, raw, || {
            s.store.vocabulary().active_terms()
        })
        .await
}

/// Delulu FM's writer: borrow the idle helper for one prompt. Dictation never waits for
/// it; while the radio holds the helper a dictation keeps its raw text.
pub(crate) fn generate(
    app: &tauri::AppHandle,
    prompt: String,
    max_tokens: u32,
    sampling: delulu_cleanup::Sampling,
    timeout: Duration,
) -> Result<(String, &'static str), delulu_radio::RadioError> {
    use delulu_radio::RadioError;
    app.state::<Shell>()
        .cleanup
        .generate(prompt, max_tokens, sampling, timeout)
        .map_err(|e| match e {
            GenerateError::Busy => RadioError::Busy,
            GenerateError::Unavailable(message) => RadioError::Unavailable(message),
            GenerateError::Writer(message) => RadioError::Writer(message),
        })
}

#[tauri::command]
pub(crate) fn get_cleanup_status(s: State<'_, Shell>) -> CleanupStatus {
    s.cleanup.status()
}
#[tauri::command]
pub(crate) fn start_cleanup(app: tauri::AppHandle, s: State<'_, Shell>) -> Result<(), String> {
    let mut settings = s.store.settings();
    if !settings.cleanup_model_ok {
        settings.cleanup_model_ok = true;
        s.store
            .save_settings(&settings)
            .map_err(|e| e.to_string())?;
    }
    start(&app);
    Ok(())
}
#[tauri::command]
pub(crate) fn cancel_cleanup_download(
    app: tauri::AppHandle,
    s: State<'_, Shell>,
) -> Result<(), String> {
    cancel_download(&app);
    let mut settings = s.store.settings();
    if settings.cleanup_model_ok {
        settings.cleanup_model_ok = false;
        s.store
            .save_settings(&settings)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CleanupModel {
    id: &'static str,
    label: &'static str,
    bytes: u64,
    license: &'static str,
    url: &'static str,
    downloaded: bool,
    default: bool,
}

// The window owns downloads of unselected models in both modes, like speech.
// Only the supervisor downloads the selected model and manages its consent.
fn models_dir(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.try_state::<Shell>()
        .map_or_else(client::models_dir, |s| s.store.models_dir())
}

#[tauri::command]
pub(crate) fn list_cleanup_models(app: tauri::AppHandle) -> Vec<CleanupModel> {
    let dir = models_dir(&app);
    delulu_models::with_role(delulu_models::Role::Cleanup)
        .map(|m| CleanupModel {
            id: m.id,
            label: m.label,
            bytes: m.bytes,
            license: m.license,
            url: m.files[0].url.split("/resolve/").next().unwrap(),
            downloaded: m.installed(&dir),
            default: m.id == delulu_models::GEMMA_4_E4B.id,
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct AlternativeDownload(Mutex<Option<Arc<AtomicBool>>>);

#[tauri::command]
pub(crate) async fn download_cleanup_model(
    app: tauri::AppHandle,
    id: String,
    progress: tauri::ipc::Channel<u64>,
    download: State<'_, AlternativeDownload>,
) -> Result<(), String> {
    let model = delulu_models::cleanup_model(&id).ok_or("Unknown cleanup model")?;
    let selected = match app.try_state::<Shell>() {
        Some(s) => s.store.settings().cleanup_model().id,
        None => client::selected_cleanup(&app)?,
    };
    if selected == model.id {
        return Err("Use Clean up text to download the selected model.".into());
    }
    let dir = models_dir(&app);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut current = download.0.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_some() {
            return Err("A cleanup model is already downloading.".into());
        }
        *current = Some(cancel.clone());
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        delulu_models::download(
            &dir,
            model,
            &mut |done, _| {
                let _ = progress.send(done);
            },
            &cancel,
        )
    })
    .await;
    *download.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    result
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn cancel_cleanup_model(download: State<'_, AlternativeDownload>) {
    if let Some(cancel) = &*download.0.lock().unwrap_or_else(|e| e.into_inner()) {
        cancel.store(true, Ordering::SeqCst);
    }
}
