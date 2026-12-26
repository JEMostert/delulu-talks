//! What the talking model may do: say something, show a card, hand a job to
//! the worker, or stop it. Display other text as a silent caption.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub title: String,
    pub text: String,
    pub rows: Vec<(String, String)>,
    pub items: Vec<String>,
    pub bars: Vec<(String, f32)>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub say: String,
    pub task: Option<String>,
    pub card: Option<Card>,
    pub stop: bool,
}

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.into();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(clip(s, 90)),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "Yes" } else { "No" }.into()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

/// Lenient on shape, strict on size. A card is data and never markup.
fn card(json: &str) -> Option<Card> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |key: &str, max| clip(v[key].as_str().unwrap_or_default(), max);
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    let card = Card {
        title: text("title", 60),
        text: text("text", 420),
        rows: list("rows")
            .iter()
            .filter_map(|r| Some((scalar(&r[0])?, scalar(&r[1])?)))
            .take(8)
            .collect(),
        items: list("items").iter().filter_map(scalar).take(8).collect(),
        bars: list("bars")
            .iter()
            .filter_map(|b| Some((scalar(&b[0])?, b[1].as_f64()? as f32)))
            .filter(|(_, n)| n.is_finite() && *n >= 0.)
            .take(8)
            .collect(),
    };
    (card
        != Card {
            title: card.title.clone(),
            ..Default::default()
        })
    .then_some(card)
}

/// Strip formatting from the plain text caption.
fn caption(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let line = line.trim().trim_start_matches('#').trim_start();
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line);
        line.replace("**", "").replace('`', "")
    });
    lines
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Reply {
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        if text.trim() == "[quiet]" {
            return out;
        }
        let mut say = String::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let Some(kind) = line.trim().strip_prefix("```") else {
                say.push_str(line);
                say.push('\n');
                continue;
            };
            let kind = kind.trim().to_ascii_lowercase();
            let mut body = Vec::new();
            let mut closed = false;
            for l in lines.by_ref() {
                if l.trim() == "```" {
                    closed = true;
                    break;
                }
                body.push(l);
            }
            if !closed {
                break;
            }
            let body = body.join("\n");
            match kind.as_str() {
                "task" if !body.trim().is_empty() && body.len() <= 6000 => {
                    out.task = Some(body.trim().into())
                }
                "task" => {}
                "stop" => out.stop = true,
                "card" => out.card = card(&body),
                _ => {
                    say.push_str(&body);
                    say.push('\n');
                }
            }
        }
        out.say = clip(&caption(&say), 4000);
        if out.say.is_empty() {
            out.say = match (&out.task, &out.card) {
                (Some(_), _) => "On it.".into(),
                (_, Some(card)) => card.title.clone(),
                _ => String::new(),
            };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_from_jobs_cards_and_stop() {
        let r = Reply::parse(
            "**On it**, opening that.\n```task\nOpen the thread\nnamed Niri.\n```\n```card\n{\"title\":\"Tests\",\"rows\":[[\"Passed\",12],[\"Failed\",null]],\"bars\":[[\"a\",2],[\"b\",-1]]}\n```",
        );
        assert_eq!(r.say, "On it, opening that.");
        assert_eq!(r.task.as_deref(), Some("Open the thread\nnamed Niri."));
        let card = r.card.unwrap();
        assert_eq!(card.rows, [("Passed".into(), "12".into())]);
        assert_eq!(card.bars, [("a".into(), 2.)]);
        assert!(Reply::parse("Stopping.\n```stop\n```").stop);
        assert_eq!(Reply::parse("```task\nGo"), Reply::default());
        assert_eq!(Reply::parse("[quiet]"), Reply::default());
    }

    #[test]
    fn broken_or_empty_blocks_do_nothing() {
        for text in [
            "Hi\n```card\nnot json\n```",
            "Hi\n```card\n{\"title\":\"x\"}\n```",
            "Hi\n```task\n\n```",
        ] {
            assert_eq!(
                Reply::parse(text),
                Reply {
                    say: "Hi".into(),
                    ..Default::default()
                }
            );
        }
        // The word alone, as speech, is not a command.
        assert!(!Reply::parse("I can stop the task for you.").stop);
        let long = format!("Hi\n```card\n{{\"text\":\"{}\"}}\n```", "é".repeat(900));
        assert_eq!(Reply::parse(&long).card.unwrap().text.chars().count(), 420);
    }
}
