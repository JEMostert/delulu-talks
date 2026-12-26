use super::*;
use serde_json::Value;

#[derive(Clone, Serialize)]
pub(super) struct Card {
    title: String,
    rows: Vec<Row>,
}

#[derive(Clone, Serialize)]
struct Row {
    label: String,
    value: String,
}

fn row(label: &str, value: &str) -> Row {
    Row {
        label: label.into(),
        value: value.chars().take(500).collect(),
    }
}
fn tasks(v: &Value) -> Result<&Vec<Value>> {
    v["tasks"]
        .as_array()
        .ok_or_else(|| "Tasks unavailable.".into())
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

fn parse(text: &str) -> Result<Value> {
    if text.eq_ignore_ascii_case("status") {
        return Ok(json!({"op":"list"}));
    }
    for (prefix, kind) in [("save draft ", "draft"), ("action items ", "actions")] {
        if text
            .get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        {
            let body = text[prefix.len()..].trim();
            if !body.is_empty() {
                return Ok(json!({"op":"submit","job":{"kind":kind,"text":body}}));
            }
        }
    }
    Err("Try status, save draft followed by text, or action items followed by notes.".into())
}

pub(super) async fn list(app: &AppHandle) -> Result<Value> {
    assistant::assistant(app.clone(), json!({"op":"list"})).await
}

/// Only numbers may cross into the companion thread. No job IDs, titles,
/// task bodies, file names, or transcripts from other sessions.
pub(super) fn counts(v: &Value) -> Result<String> {
    let running = tasks(v)?
        .iter()
        .filter(|t| t["status"] == "running")
        .count();
    let waiting = v["waiting"].as_u64().ok_or("Missing queue counts.")?;
    Ok(format!("{running} running, {waiting} waiting"))
}

fn status(v: &Value) -> Result<(String, Card)> {
    let reply = format!("You have {}.", counts(v)?);
    let mut rows = vec![
        row("Waiting", &format!("{} of {}", v["waiting"], v["capacity"])),
        row("Workers", &v["workers"].to_string()),
    ];
    for task in tasks(v)?.iter().take(3) {
        rows.push(row(field(task, "title"), field(task, "status")))
    }
    Ok((
        reply,
        Card {
            title: "Task queue".into(),
            rows,
        },
    ))
}

fn outcome(v: &Value, id: &str) -> Result<Option<(String, Card)>> {
    let task = tasks(v)?
        .iter()
        .find(|t| t["id"] == id)
        .ok_or("Task no longer listed. Check Tasks.")?;
    let status = field(task, "status");
    let reply = match status {
        "queued" | "running" | "blocked" => return Ok(None),
        "done" if task["kind"] == "draft" => "I saved the draft and verified its contents.".into(),
        "done" => field(task, "result").to_string(),
        "cancelled" | "interrupted" | "paused" | "failed" => {
            format!("Task {status}. Check Tasks for details.")
        }
        _ => return Err("Unknown task state. Check Tasks.".into()),
    };
    let mut rows = vec![
        row("Task", id),
        row("Status", status),
        row("Details", field(task, "detail")),
    ];
    if status == "done" && task["kind"] == "draft" {
        rows.push(row("File", field(task, "result")))
    }
    Ok(Some((
        reply,
        Card {
            title: field(task, "title").into(),
            rows,
        },
    )))
}

pub(super) async fn send(
    app: &AppHandle,
    d: &Dive,
    epoch: u64,
    text: &str,
    composed: bool,
) -> Result<()> {
    let request = parse(text)?;
    let submit = request["op"] == "submit";
    {
        let mut s = d.lock();
        if !s.live(epoch) || s.listening || s.transcribing {
            return Err("Finish recording before sending.".into());
        }
        if submit {
            if s.local.is_some() {
                return Err(
                    "Your previous local task is in Tasks. Wait for its result first.".into(),
                );
            }
            s.local = Some(String::new());
        }
    }
    let reply = assistant::assistant(app.clone(), request).await;
    if !submit {
        let (answer, card) = status(&reply?)?;
        d.update(epoch, |s| {
            s.view.card = Some(card);
            s.view.error.clear();
            if composed {
                s.view.asked = text.into();
                s.view.transcript.clear()
            }
            s.view.reply = answer.clone();
            media::answer(app, d, s, &answer);
        });
        return Ok(());
    }
    let id = match reply.and_then(|v| {
        v["submitted"][0]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "Check Tasks before retrying.".into())
    }) {
        Ok(id) => id,
        Err(e) => {
            d.update(epoch, |s| s.local = None);
            return Err(e);
        }
    };
    if !d.update(epoch, |s| {
        s.view.error.clear();
        s.view.asked = text.into();
        s.view.transcript.clear();
        s.view.reply = "Submitted to Tasks.".into();
        s.view.card = Some(Card {
            title: "Local task".into(),
            rows: vec![row("Task", &id)],
        });
        s.local = Some(id.clone());
    }) {
        return Ok(());
    }
    let app = app.clone();
    let d = d.clone();
    tokio::spawn(async move {
        for delay in [80, 160, 320, 640]
            .into_iter()
            .chain(std::iter::repeat_n(1200, 50))
        {
            sleep(Duration::from_millis(delay)).await;
            if !d.lock().live(epoch) {
                return;
            }
            match list(&app).await.and_then(|v| outcome(&v, &id)) {
                Ok(None) => continue,
                Ok(Some((answer, card))) => {
                    d.update(epoch, |s| {
                        s.local = None;
                        s.view.card = Some(card);
                        s.view.reply = answer.clone();
                        media::answer(&app, &d, s, &answer);
                    });
                }
                Err(message) => {
                    d.update(epoch, |s| {
                        s.local = None;
                        s.view.error = message;
                    });
                }
            }
            return;
        }
        d.update(epoch, |s| {
            s.local = None;
            s.view.reply = "Still pending. Follow progress in Tasks.".into()
        });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allowlist_preserves_literal_text() {
        assert_eq!(
            parse("Save draft echo $HOME").unwrap(),
            json!({"op":"submit","job":{"kind":"draft","text":"echo $HOME"}})
        );
        assert_eq!(
            parse("action items  Buy tea").unwrap()["job"]["kind"],
            "actions"
        );
        for bad in [
            "run tests",
            "status && quit",
            "rm -r",
            "save draft ",
            "🦪🦪🦪",
        ] {
            assert!(parse(bad).is_err())
        }
    }
    #[test]
    fn report_only_the_submitted_job() {
        let mut v = json!({"waiting":1,"tasks":[{"id":"other","status":"done","result":"private"},{"id":"a","kind":"draft","status":"running"}]});
        assert_eq!(counts(&v).unwrap(), "1 running, 1 waiting");
        assert!(outcome(&v, "a").unwrap().is_none());
        v["tasks"][1]["status"] = json!("failed");
        assert!(!outcome(&v, "a").unwrap().unwrap().0.contains("saved"));
        assert!(outcome(&v, "missing").is_err());
    }
}
