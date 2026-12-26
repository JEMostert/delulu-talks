use super::*;

#[tauri::command]
pub(crate) fn get_status(s: State<'_, Shell>) -> Status {
    status_value(&s)
}
/// Settings as the UI sees them, with the first-run flag from the app state.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    first_run_done: bool,
}
fn settings_view(s: &Shell, settings: Settings) -> SettingsView {
    SettingsView {
        settings,
        first_run_done: s.store.state().first_run_done,
    }
}
#[tauri::command]
pub(crate) fn get_settings(s: State<'_, Shell>) -> SettingsView {
    settings_view(&s, s.store.settings())
}
#[derive(Debug, PartialEq)]
pub(crate) struct SettingsDiff {
    pub(crate) model: bool,
    pub(crate) autostart: bool,
    pub(crate) cleanup: bool,
    pub(crate) radio: bool,
}
pub(crate) fn settings_diff(old: &Settings, new: &Settings) -> SettingsDiff {
    SettingsDiff {
        model: old.model != new.model,
        autostart: old.start_at_login != new.start_at_login,
        cleanup: old.cleanup != new.cleanup || old.cleanup_model != new.cleanup_model,
        radio: old.radio != new.radio,
    }
}
/// Start at login: an XDG autostart entry in `$XDG_CONFIG_HOME/autostart`
/// (`~/.config/autostart` when it is unset). The autostart plugin always wrote
/// to `~/.config/autostart`, which a session with its own XDG_CONFIG_HOME never
/// reads; the entry keeps the plugin's file name. Debug builds
/// leave it alone.
pub(crate) fn apply_autostart(enabled: bool) -> Result<(), String> {
    if cfg!(debug_assertions) || cfg!(target_os = "macos") {
        return Ok(());
    }
    let dir = dirs::config_dir()
        .ok_or("No configuration folder")?
        .join("autostart");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    autostart_entry(&dir, &exe, enabled).map_err(|e| format!("Start at login: {e}"))
}

fn autostart_entry(
    dir: &std::path::Path,
    exe: &std::path::Path,
    enabled: bool,
) -> std::io::Result<()> {
    // Keep the filename used by existing installations. A second entry
    // would start two copies or leave the old one enabled after opt-out.
    let file = dir.join("Delulu Talks.desktop");
    if !enabled {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        &file,
        format!(
            "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Delulu\n\
             Comment=Start Delulu at login\nExec=\"{}\" --hidden\n\
             StartupNotify=false\nTerminal=false\n",
            exe.display()
        ),
    )
}

#[cfg(test)]
mod autostart_tests {
    use super::autostart_entry;
    use std::path::Path;

    #[test]
    fn start_at_login_writes_a_hidden_start_and_removes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("autostart");
        let exe = Path::new("/usr/bin/delulu-talks");
        autostart_entry(&dir, exe, true).unwrap();
        let entry = std::fs::read_to_string(dir.join("Delulu Talks.desktop")).unwrap();
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nName=Delulu\n"));
        assert_eq!(dir.read_dir().unwrap().count(), 1);
        assert!(entry.contains("\nExec=\"/usr/bin/delulu-talks\" --hidden\n"));
        autostart_entry(&dir, exe, false).unwrap();
        assert!(!dir.join("Delulu Talks.desktop").exists());
        // Turning it off again, or with no entry, is not an error.
        autostart_entry(&dir, exe, false).unwrap();
    }
}

#[tauri::command]
pub(crate) fn set_settings(
    app: tauri::AppHandle,
    s: State<'_, Shell>,
    mut settings: Settings,
) -> Result<SettingsView, String> {
    let old = s.store.settings();
    // Internal flag: the app owns it, so a stale UI copy can't reset it.
    settings.inherit_cleanup_consent(&old);
    let diff = settings_diff(&old, &settings);
    if (diff.model || old.cleanup_model != settings.cleanup_model)
        && model_change_blocked(&status_value(&s).phase)
    {
        return Err("Wait for dictation or model loading to finish".into());
    }
    s.store
        .save_settings(&settings)
        .map_err(|e| e.to_string())?;
    if diff.autostart {
        apply_autostart(settings.start_at_login)?;
    }
    if !settings.overlay {
        s.pill.hide();
    }
    // A model that isn't downloaded yet loads when its download finishes; until
    // then the current one keeps working.
    if diff.model && delulu_stt::is_downloaded(&s.store.models_dir(), &settings.model) {
        load_model(&app, settings.model.clone());
    }
    if diff.cleanup {
        cleanup::sync(&app);
        radio::models_changed(&app);
    }
    if !settings.smart_context {
        context::clear(&app);
    }
    if diff.radio && !settings.radio {
        radio::disable(&app);
    }
    Ok(settings_view(&s, settings))
}
#[tauri::command]
pub(crate) fn list_microphones() -> Result<Vec<delulu_audio::InputDevice>, String> {
    delulu_audio::list_inputs().map_err(|e| e.to_string())
}
#[derive(Serialize)]
pub(crate) struct Language {
    code: &'static str,
    name: &'static str,
}
#[tauri::command]
pub(crate) fn list_languages() -> Vec<Language> {
    delulu_stt::languages()
        .into_iter()
        .map(|(code, name)| Language { code, name })
        .collect()
}
#[tauri::command]
pub(crate) fn start_mic_test(app: tauri::AppHandle, s: State<'_, Shell>) -> Result<(), String> {
    if matches!(
        status_value(&s).phase.as_str(),
        "recording" | "transcribing"
    ) {
        return Err("Dictation is in progress".into());
    }
    if s.mic.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    crate::assistant::cancel_voice(&app);
    let app2 = app.clone();
    if let Err(e) = s.recorder.start(
        s.store.settings().microphone.as_deref(),
        Box::new(move |level| {
            let _ = app2.emit("mic-level", level);
        }),
    ) {
        s.mic.store(false, Ordering::SeqCst);
        return Err(e.to_string());
    }
    Ok(())
}
#[tauri::command]
pub(crate) fn stop_mic_test(s: State<'_, Shell>) {
    if s.mic.swap(false, Ordering::SeqCst) {
        s.recorder.cancel();
    }
}
#[tauri::command]
pub(crate) fn start_dictation(app: tauri::AppHandle) {
    start(&app);
}
#[tauri::command]
pub(crate) fn stop_dictation(app: tauri::AppHandle) {
    stop(&app, Instant::now());
}
pub(crate) async fn bind_hotkey(app: &tauri::AppHandle) {
    let shell = app.state::<Shell>();
    if shell.no_portals {
        return;
    }
    let mut guard = shell.hotkey.lock().await;
    if guard.is_some() {
        return;
    }
    #[cfg(target_os = "linux")]
    if crate::niri::niri_shortcut().await.is_some() {
        // Niri already sends the gesture through single-instance IPC.
        return;
    }
    let callback_app = app.clone();
    let (hotkey, status) = Hotkey::bind(
        delulu_desktop::hotkey::DEFAULT_TRIGGER,
        shell.events.clone(),
        Box::new(move |status| update(&callback_app, |s| s.hotkey = status)),
    )
    .await;
    *guard = hotkey;
    update(app, |s| s.hotkey = status);
}
#[tauri::command]
pub(crate) async fn prepare_insert(app: tauri::AppHandle) -> delulu_desktop::insert::InsertStatus {
    prepare_typing(app, true).await
}

pub(crate) async fn prepare_typing(
    app: tauri::AppHandle,
    prompt: bool,
) -> delulu_desktop::insert::InsertStatus {
    let shell = app.state::<Shell>();
    if shell.no_portals {
        return status_value(&shell).insert;
    }
    bind_hotkey(&app).await;
    let status = if prompt
        && (!cfg!(target_os = "macos") || shell.store.settings().insert != InsertMode::Off)
    {
        shell.inserter.prepare().await
    } else {
        shell.inserter.status()
    };
    update(&app, |s| s.insert = status.clone());
    status
}
#[tauri::command]
pub(crate) async fn change_hotkey(app: tauri::AppHandle) -> Result<(), String> {
    let s = app.state::<Shell>();
    if s.no_portals {
        return Err("Hotkey is unavailable".into());
    }
    {
        let mut hotkey = s.hotkey.lock().await;
        if let Some(h) = hotkey
            .as_ref()
            .filter(|h| cfg!(target_os = "macos") || h.status().bound)
        {
            return h.configure().await;
        }
        // Skipped or declined during first run: drop the unbound session and bind again.
        if let Some(h) = hotkey.take() {
            h.close().await;
        }
    }
    bind_hotkey(&app).await;
    Ok(())
}
#[tauri::command]
pub(crate) fn get_history(
    s: State<'_, Shell>,
    query: Option<String>,
    limit: usize,
) -> Vec<HistoryEntry> {
    s.store.history(query.as_deref(), limit)
}
#[tauri::command]
pub(crate) async fn get_history_page(
    s: State<'_, Shell>,
    query: Option<String>,
    since: Option<i64>,
    offset: u32,
    limit: u32,
) -> Result<delulu_store::HistoryPage, String> {
    let store = s.store.clone();
    let limit = if limit == 0 {
        delulu_daemon::server::HISTORY_PAGE
    } else {
        limit
    };
    tauri::async_runtime::spawn_blocking(move || {
        store.history_page(query.as_deref(), since, offset, limit)
    })
    .await
    .map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) fn delete_history(s: State<'_, Shell>, id: String) -> Result<(), String> {
    s.store.delete_history(&id).map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) fn clear_history(s: State<'_, Shell>) -> Result<(), String> {
    s.store.clear_history().map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) fn copy_text(s: State<'_, Shell>, text: String) -> Result<(), String> {
    s.inserter.copy(&text).map_err(|e| e.to_string())
}
#[tauri::command]
/// `raw` inserts what was said before cleanup, when the entry has it.
pub(crate) async fn reinsert(app: tauri::AppHandle, id: String, raw: Option<bool>) -> InsertResult {
    let s = app.state::<Shell>();
    let entry = s.store.history_entry(&id);
    if let Some(entry) = entry {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let text = match (raw, &entry.raw) {
            (Some(true), Some(raw)) => raw,
            _ => &entry.text,
        };
        deliver(
            &s.inserter,
            text,
            s.store.settings().insert,
            false,
            s.no_portals,
            if s.no_portals {
                Default::default()
            } else {
                s.inserter.target()
            },
        )
        .await
    } else {
        InsertResult::Failed {
            reason: "Transcript not found".into(),
        }
    }
}
#[tauri::command]
pub(crate) fn finish_first_run(app: tauri::AppHandle, s: State<'_, Shell>) -> Result<(), String> {
    let mut state = s.store.state();
    let first_setup = !state.first_run_done;
    state.first_run_done = true;
    s.store.save_state(&state).map_err(|e| e.to_string())?;
    // The first-run Model step disclosed the cleanup download.
    let mut settings = s.store.settings();
    settings.cleanup_model_ok |= first_setup && settings.cleanup;
    s.store
        .save_settings(&settings)
        .map_err(|e| e.to_string())?;
    if status_value(&s).model.is_some() {
        phase(&app, "idle", None);
    }
    cleanup::sync(&app);
    Ok(())
}
