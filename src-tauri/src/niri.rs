//! Niri can launch Delulu directly without registering a portal shortcut.
//! Read only unambiguous direct bindings. Editing replaces one KDL identifier.
use kdl::{KdlDocument, KdlNode};
use std::{
    fs,
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(serde::Serialize, Debug, PartialEq)]
pub(crate) struct Shortcut {
    trigger: String,
    hold: bool,
}

fn path() -> Option<PathBuf> {
    if std::env::var("DELULU_NO_PORTALS").as_deref() == Ok("1")
        || std::env::var_os("NIRI_SOCKET").is_none_or(|s| s.is_empty())
    {
        return None;
    }
    std::env::var_os("NIRI_CONFIG")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::config_dir()?.join("niri/config.kdl")))
}

fn toggle(n: &KdlNode) -> bool {
    n.name().value() == "spawn"
        && n.children().is_none()
        && n.entries().len() == 2
        && matches!(
            n.get(0).and_then(|v| v.value().as_string()),
            Some("delulu-talks" | "/usr/bin/delulu-talks")
        )
        && n.get(1).and_then(|v| v.value().as_string()) == Some("--toggle")
}

fn children(n: &KdlNode) -> &[KdlNode] {
    n.children().map(KdlDocument::nodes).unwrap_or_default()
}

fn parse(source: &str) -> Option<(Shortcut, Range<usize>)> {
    let doc: KdlDocument = source.parse().ok()?;
    let modifier = doc
        .get("input")
        .and_then(KdlNode::children)
        .and_then(|d| d.get_arg("mod-key"))
        .and_then(|v| v.as_string())
        .unwrap_or("Super");
    let mut found = None;
    let mut used = std::collections::HashSet::new();
    let mut collision = std::collections::HashSet::new();
    let canonical = |trigger: &str| {
        let mut keys = trigger
            .split('+')
            .map(|key| match key.to_lowercase().as_str() {
                "mod" => modifier.to_lowercase(),
                "control" => "ctrl".into(),
                "win" | "logo" => "super".into(),
                other => other.to_owned(),
            })
            .collect::<Vec<_>>();
        keys.sort();
        keys
    };
    for key in doc
        .nodes()
        .iter()
        .filter(|n| n.name().value() == "binds")
        .flat_map(children)
    {
        let normalized = canonical(key.name().value());
        if !used.insert(normalized.clone()) {
            collision.insert(normalized);
        }
        let hold = match children(key) {
            [spawn] if toggle(spawn) => false,
            [a, b]
                if matches!(
                    (a.name().value(), b.name().value()),
                    ("press", "release") | ("release", "press")
                ) && [a, b]
                    .iter()
                    .all(|n| matches!(children(n),[spawn] if toggle(spawn))) =>
            {
                true
            }
            _ => continue,
        };
        if found.is_some() {
            return None;
        }
        let name = key.name();
        let trigger = name
            .value()
            .split('+')
            .map(|k| {
                if k.eq_ignore_ascii_case("Mod") {
                    modifier
                } else {
                    k
                }
            })
            .collect::<Vec<_>>()
            .join("+");
        let span = name.span();
        found = Some((
            Shortcut { trigger, hold },
            span.offset()..span.offset() + span.len(),
        ));
    }
    found.filter(|(binding, _)| !collision.contains(&canonical(&binding.trigger)))
}

fn valid(path: &Path) -> bool {
    Command::new("/usr/bin/niri")
        .args(["validate", "-c"])
        .arg(path)
        .output()
        .is_ok_and(|o| o.status.success())
}

pub(crate) fn detected() -> Option<Shortcut> {
    let path = path()?;
    let (shortcut, _) = parse(&fs::read_to_string(&path).ok()?)?;
    valid(&path).then_some(shortcut)
}

fn allowed(trigger: &str) -> bool {
    let mut parts = trigger.split('+').collect::<Vec<_>>();
    let Some(key) = parts.pop() else {
        return false;
    };
    (1..=4).contains(&parts.len())
        && parts.iter().any(|m| matches!(*m, "Super" | "Ctrl" | "Alt"))
        && parts
            .iter()
            .all(|m| matches!(*m, "Super" | "Ctrl" | "Alt" | "Shift"))
        && (key == "Space"
            || (key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric())
            || key
                .strip_prefix('F')
                .and_then(|s| s.parse::<u8>().ok())
                .is_some_and(|n| (1..=12).contains(&n)))
}

fn replace(path: &Path, current: &str, trigger: &str) -> Result<Shortcut, String> {
    const CHANGED: &str = "The Niri binding changed. Reopen Talks to refresh it.";
    const FAILED: &str = "Could not save your Niri shortcut. Check the permissions on config.kdl.";
    if !allowed(trigger) {
        return Err("Use Super, Ctrl or Alt with a letter, digit, Space or F1–F12.".into());
    }
    let meta = fs::symlink_metadata(path).map_err(|_| FAILED)?;
    if !meta.is_file() || meta.permissions().readonly() {
        return Err("Edit this linked or read-only shortcut in your Niri configuration.".into());
    }
    let original = fs::read_to_string(path).map_err(|_| FAILED)?;
    let (old, range) = parse(&original).ok_or(CHANGED)?;
    if old.trigger != current {
        return Err(CHANGED.into());
    }
    if trigger == current {
        return Ok(old);
    }
    let mut changed = original.clone();
    changed.replace_range(range, trigger);
    let (new, _) = parse(&changed)
        .filter(|(k, _)| k.trigger == trigger && k.hold == old.hold)
        .ok_or("That shortcut is already in use. Try another key.")?;
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(FAILED)?).map_err(|_| FAILED)?;
    temp.write_all(changed.as_bytes()).map_err(|_| FAILED)?;
    if !valid(temp.path()) {
        return Err(
            "Niri rejected this shortcut. Check for an existing binding and try another key."
                .into(),
        );
    }
    if fs::read_to_string(path).as_deref().ok() != Some(&original) {
        return Err(CHANGED.into());
    }
    temp.as_file()
        .set_permissions(meta.permissions())
        .map_err(|_| FAILED)?;
    temp.persist(path).map_err(|_| FAILED)?;
    Ok(new)
}

#[tauri::command]
pub(crate) async fn niri_shortcut() -> Option<Shortcut> {
    tokio::task::spawn_blocking(detected).await.ok().flatten()
}

#[tauri::command]
pub(crate) async fn set_niri_shortcut(
    current: String,
    trigger: String,
) -> Result<Shortcut, String> {
    let path = path().ok_or("Niri is unavailable.")?;
    tokio::task::spawn_blocking(move || replace(&path, &current, &trigger))
        .await
        .map_err(|_| "Could not change the shortcut.")?
}

#[cfg(test)]
mod tests {
    use super::*;
    const CONFIG: &str = r#"// Delulu 🎙
binds {
    Mod+Z hotkey-overlay-title="Talk" {
        press { spawn "delulu-talks" "--toggle"; }
        release { spawn "delulu-talks" "--toggle"; }
    }
    Mod+T { spawn "terminal"; }
}
"#;
    #[test]
    fn recognize_only_active_exact_bindings() {
        let (key, span) = parse(CONFIG).unwrap();
        assert!(key.hold);
        assert_eq!(key.trigger, "Super+Z");
        assert_eq!(&CONFIG[span], "Mod+Z");
        for bad in [
            CONFIG.replacen("--toggle", "--hidden", 1),
            CONFIG.replace("Mod+Z", "/- Mod+Z"),
            CONFIG.repeat(2),
            CONFIG.replace("delulu-talks", "other"),
        ] {
            assert!(parse(&bad).is_none());
        }
        let (single, _) =
            parse("binds { Alt+K { spawn \"/usr/bin/delulu-talks\" \"--toggle\"; }; }").unwrap();
        assert!(!single.hold);
    }

    #[test]
    fn shortcut_input_cannot_supply_a_command() {
        assert!(allowed("Super+Shift+Q"));
        for bad in [
            "Y",
            "Shift+G",
            "Alt+Z { quit; }",
            "Ctrl+X\n",
            "Ctrl+F99",
            "Super+;",
        ] {
            assert!(!allowed(bad));
        }
    }

    #[test]
    fn validated_edit_preserves_every_other_byte() {
        if !Path::new("/usr/bin/niri").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.kdl");
        fs::write(&path, CONFIG).unwrap();
        assert!(replace(&path, "Alt+Z", "Ctrl+L").is_err());
        assert!(replace(&path, "Super+Z", "Super+T").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), CONFIG);
        replace(&path, "Super+Z", "Ctrl+L").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            CONFIG.replace("Mod+Z", "Ctrl+L")
        );
    }
}
