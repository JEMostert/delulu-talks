//! Window-local gesture planning. There is deliberately no fallback to
//! activation, AgentInput, a virtual pointer, uinput or a shared keyboard.

use serde::Deserialize;

use crate::{Protocol, Snapshot, Window};

pub(crate) const NO_INPUT: &str =
    "Observation only. Niri cannot guarantee exclusive input across all windows of a client.";

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Enter,
    Tab,
    Escape,
    Backspace,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Gesture {
    Click {
        at: Point,
    },
    Drag {
        from: Point,
        to: Point,
        duration_ms: u32,
    },
    Scroll {
        at: Point,
        dx: f64,
        dy: f64,
    },
    Text {
        text: String,
    },
    Key {
        key: Key,
    },
}

#[derive(PartialEq)]
enum Action {
    Motion(Point),
    Button(bool),
    Scroll(f64, f64),
    Key(Key, bool),
    Text(String),
}

struct Step {
    ms: u32,
    action: Action,
}

impl Gesture {
    fn plan(self, window: &Window) -> Result<Vec<Step>, String> {
        let motion = |p: Point| {
            let inside =
                |v: f64, limit: i32| v.is_finite() && v >= 0. && v < f64::from(limit.min(1 << 23));
            if !inside(p.x, window.width) || !inside(p.y, window.height) {
                return Err("Point is outside the selected window.");
            }
            // Wayland uses signed 24.8 fixed point. Floor to avoid rounding
            // the last representable subpixel out of the selected surface.
            Ok(Action::Motion(Point {
                x: (p.x * 256.).floor() / 256.,
                y: (p.y * 256.).floor() / 256.,
            }))
        };
        let mut steps = Vec::new();
        let mut push = |ms, action| steps.push(Step { ms, action });
        match self {
            Gesture::Click { at } => {
                push(0, motion(at)?);
                push(0, Action::Button(true));
                push(40, Action::Button(false));
            }
            Gesture::Drag {
                from,
                to,
                duration_ms,
            } => {
                if !(16..=5000).contains(&duration_ms) || motion(from)? == motion(to)? {
                    return Err("Use distinct drag endpoints and 16–5000 ms.".into());
                }
                push(0, motion(from)?);
                push(0, Action::Button(true));
                let count = duration_ms.div_ceil(8);
                for i in 1..=count {
                    let t = f64::from(i) / f64::from(count);
                    let p = if i == count {
                        to
                    } else {
                        Point {
                            x: from.x + (to.x - from.x) * t,
                            y: from.y + (to.y - from.y) * t,
                        }
                    };
                    push(i * duration_ms / count, motion(p)?);
                }
                push(duration_ms, Action::Button(false));
            }
            Gesture::Scroll { at, dx, dy } => {
                if ![dx, dy].iter().all(|d| d.is_finite() && d.abs() <= 4096.)
                    || (dx == 0. && dy == 0.)
                {
                    return Err("Invalid scroll distance.".into());
                }
                push(0, motion(at)?);
                push(0, Action::Scroll(dx, dy));
            }
            Gesture::Key { key } => {
                push(0, Action::Key(key, true));
                push(40, Action::Key(key, false));
            }
            Gesture::Text { text } => {
                if text.is_empty() || text.len() > 4096 || text.chars().any(char::is_control) {
                    return Err("Use 1–4096 bytes of plain text without control characters.".into());
                }
                push(0, Action::Text(text));
            }
        }
        Ok(steps)
    }
}

/// A compositor must own this transaction. It must bind the current surface
/// and *whole client*, atomically check takeover/lock before every event,
/// revoke on loss and release held inputs even on sender disconnect. No JSON
/// field or advertised protocol can supply such authority.
trait ExclusiveSeat {
    fn claim(&mut self, target: &Window) -> Result<(), String>;
    fn deliver_if_owned(&mut self, at_ms: u32, action: &Action) -> Result<(), String>;
    fn release(&mut self);
}

struct Claim<'a>(&'a mut dyn ExclusiveSeat);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

pub(super) fn request(view: &Snapshot, token: &str, gesture: Gesture) -> Result<(), String> {
    // Stock Niri and the experimental AgentInput patch both lack this contract.
    dispatch(view, token, gesture, None)
}

fn dispatch(
    view: &Snapshot,
    token: &str,
    gesture: Gesture,
    seat: Option<&mut dyn ExclusiveSeat>,
) -> Result<(), String> {
    let target = view
        .windows
        .iter()
        .find(|w| w.token == token && view.connected)
        .ok_or("Select a current window first.")?;
    if target.protocol != Protocol::Wayland || target.pid.is_none() {
        return Err("Independent input requires a verified native Wayland client.".into());
    }
    if view
        .windows
        .iter()
        .any(|w| w.focused && w.pid == target.pid)
    {
        return Err("A window of this application has human focus. Input blocked.".into());
    }
    let steps = gesture.plan(target)?;
    let seat = seat.ok_or(NO_INPUT)?;
    seat.claim(target)?;
    let claim = Claim(seat);
    for step in steps {
        claim.0.deliver_if_owned(step.ms, &step.action)?;
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
