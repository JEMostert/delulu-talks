//! The words and card under Dive's pearl.

use super::super::rounded;
use super::{Card, SIZE};
use crate::text::Font;
use tiny_skia::{FillRule, Paint, Pixmap, Transform};

const TEXT: f32 = 13.;
const LINE: f32 = 18.;
const PAD: f32 = 16.;
const CARD: f32 = 400.;
const CAPTION: f32 = 368.;
const INK: [u8; 4] = [242, 252, 255, 255];
const SOFT: [u8; 4] = [158, 192, 214, 255];
const GLASS: [u8; 4] = [8, 26, 43, 244];
const EDGE: [u8; 4] = [178, 224, 255, 46];
const BAR: [u8; 4] = [95, 220, 205, 255];
const TRACK: [u8; 4] = [178, 224, 255, 30];

/// One shape in logical pixels, positioned relative to the panel's top.
enum Mark {
    Box([f32; 4], f32, [u8; 4]),
    Text(String, f32, [f32; 2], [u8; 4]),
}

/// The embedded face is a subset. Leave out what it would draw as a box.
fn clean(font: &Font, text: &str) -> String {
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| font.has(*c))
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn fit(font: &Font, text: &str, size: f32, width: f32) -> String {
    let measure = |s: &str| font.extents(s, size).x_advance;
    if measure(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = measure("…");
    for c in text.chars() {
        used += measure(c.encode_utf8(&mut [0; 4]));
        if used > width {
            break;
        }
        out.push(c);
    }
    out.truncate(out.trim_end().len());
    out + "…"
}

/// Words onto lines, breaking inside a word only when it is wider than one.
/// Text beyond the last line ends in an ellipsis.
fn wrap(font: &Font, text: &str, size: f32, width: f32, max: usize) -> Vec<String> {
    let measure = |s: &str| font.extents(s, size).x_advance;
    let mut lines = vec![String::new()];
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(' ').map_or(rest.len(), |i| i + 1);
        let word = &rest[..end];
        let count = lines.len();
        let line = lines.last_mut().unwrap();
        if measure(line) + measure(word.trim_end()) <= width {
            line.push_str(word);
            rest = &rest[end..];
            continue;
        }
        if count == max {
            *line = fit(font, &format!("{line}{rest}"), size, width);
            break;
        }
        if line.is_empty() {
            let mut used = 0.;
            let cut = word
                .char_indices()
                .find_map(|(i, c)| {
                    used += measure(c.encode_utf8(&mut [0; 4]));
                    (used > width && i > 0).then_some(i)
                })
                .unwrap_or(word.len());
            line.push_str(&word[..cut]);
            rest = &rest[cut..];
        }
        lines.push(String::new());
    }
    for line in &mut lines {
        line.truncate(line.trim_end().len());
    }
    lines.retain(|l| !l.is_empty());
    lines
}

fn caption(font: &Font, text: &str, marks: &mut Vec<Mark>) -> f32 {
    let widest = |lines: &[String]| {
        lines
            .iter()
            .map(|l| font.extents(l, TEXT).x_advance)
            .fold(0., f32::max)
    };
    let mut lines = wrap(font, text, TEXT, CAPTION - 2. * PAD, 6);
    // Narrow the lines while that adds none, so the last is not one word.
    let mut width = widest(&lines);
    while width > 90. {
        let next = wrap(font, text, TEXT, width - 6., 6);
        if next.len() != lines.len() || widest(&next) >= width {
            break;
        }
        width = widest(&next);
        lines = next;
    }
    if lines.is_empty() {
        return 0.;
    }
    let center = SIZE.0 as f32 / 2.;
    let width = width + 2. * PAD;
    let height = LINE * lines.len() as f32 + 17.;
    marks.push(Mark::Box(
        [center - width / 2., 0., width, height],
        14.,
        GLASS,
    ));
    for (i, line) in lines.into_iter().enumerate() {
        let x = center - font.extents(&line, TEXT).x_advance / 2.;
        marks.push(Mark::Text(line, TEXT, [x, 21. + LINE * i as f32], INK));
    }
    height
}

/// Returns the bottom. Leaves out whole entries that would not fit in `room`.
fn card(font: &Font, card: &Card, top: f32, room: f32, marks: &mut Vec<Mark>) -> f32 {
    let left = (SIZE.0 as f32 - CARD) / 2. + PAD;
    let inner = CARD - 2. * PAD;
    let right = left + inner;
    let start = marks.len();
    let limit = room - PAD;
    let mut y = top + 13.;
    let text = |s: &str| clean(font, s);
    let title = fit(font, &text(&card.title), 15., inner);
    if !title.is_empty() {
        marks.push(Mark::Text(title, 15., [left, y + 14.], INK));
        y += 26.;
    }
    for line in wrap(font, &text(&card.text), TEXT, inner, 8) {
        if y + LINE > limit {
            break;
        }
        marks.push(Mark::Text(line, TEXT, [left, y + 13.], INK));
        y += LINE;
    }
    if !card.text.is_empty() {
        y += 4.;
    }
    for (label, value) in &card.rows {
        if y + 27. > limit {
            break;
        }
        let value = fit(font, &text(value), TEXT, inner * 0.6);
        let used = font.extents(&value, TEXT).x_advance;
        let label = fit(font, &text(label), TEXT, inner - used - 14.);
        marks.push(Mark::Box([left, y, inner, 1.], 0., EDGE));
        marks.push(Mark::Text(label, TEXT, [left, y + 18.], SOFT));
        marks.push(Mark::Text(value, TEXT, [right - used, y + 18.], INK));
        y += 27.;
    }
    for item in &card.items {
        let lines = wrap(font, &text(item), TEXT, inner - 15., 2);
        if y + LINE * lines.len() as f32 > limit {
            break;
        }
        marks.push(Mark::Box([left + 1., y + 6., 6., 6.], 3., BAR));
        for line in lines {
            marks.push(Mark::Text(line, TEXT, [left + 15., y + 13.], INK));
            y += LINE;
        }
        y += 4.;
    }
    // Bars share one scale from zero, so their lengths can be compared.
    let most = card.bars.iter().map(|b| b.1).fold(0., f32::max);
    for (label, value) in &card.bars {
        if y + 33. > limit {
            break;
        }
        let shown = if value.fract() == 0. {
            format!("{value:.0}")
        } else {
            format!("{value:.1}")
        };
        let used = font.extents(&shown, TEXT).x_advance;
        let label = fit(font, &text(label), TEXT, inner - used - 14.);
        marks.push(Mark::Text(label, TEXT, [left, y + 13.], SOFT));
        marks.push(Mark::Text(shown, TEXT, [right - used, y + 13.], INK));
        marks.push(Mark::Box([left, y + 19., inner, 6.], 3., TRACK));
        if most > 0. && *value > 0. {
            let length = (inner * value / most).max(6.);
            marks.push(Mark::Box([left, y + 19., length, 6.], 3., BAR));
        }
        y += 33.;
    }
    if marks.len() == start {
        return top;
    }
    let area = [left - PAD, top, CARD, y + 8. - top];
    marks.insert(start, Mark::Box(area, 18., GLASS));
    y + 8.
}

pub(super) fn draw(
    font: &Font,
    label: &str,
    content: Option<&Card>,
    scale: f32,
    max: (u32, u32),
) -> Option<Pixmap> {
    let mut marks = Vec::new();
    let mut bottom = caption(font, &clean(font, label), &mut marks);
    if let Some(content) = content {
        let top = if bottom > 0. { bottom + 8. } else { 0. };
        bottom = card(font, content, top, max.1 as f32 / scale, &mut marks).max(bottom);
    }
    let height = ((bottom * scale).ceil() as u32).min(max.1);
    let mut out = Pixmap::new(max.0, height)?;
    let transform = Transform::from_scale(scale, scale);
    for mark in marks {
        let (path, [r, g, b, a]) = match mark {
            Mark::Box([x, y, w, h], radius, color) => (
                rounded(x.into(), y.into(), w.into(), h.into(), radius.into()),
                color,
            ),
            Mark::Text(text, size, [x, y], color) => (font.path(&text, size, x, y), color),
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(r, g, b, a);
        if let Some(path) = path {
            out.fill_path(&path, &paint, FillRule::Winding, transform, None);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_ellipsizes_only_the_overflow() {
        let font = Font::embedded();
        let width = |s: &String| font.extents(s, TEXT).x_advance;
        let phrase = "All 12 tests passed. I’m still waiting for the transcript of the meeting.";
        let lines = wrap(&font, phrase, TEXT, 200., 6);
        assert_eq!(lines.join(" "), phrase);
        assert!(lines.len() > 1 && lines.iter().all(|l| width(l) <= 200.));
        let lines = wrap(&font, &"é".repeat(400), TEXT, 200., 3);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].ends_with('…') && lines.iter().all(|l| width(l) <= 200.));
        assert!(wrap(&font, "", TEXT, 200., 3).is_empty());
    }

    #[test]
    fn unsupported_glyphs_disappear_instead_of_drawing_boxes() {
        let font = Font::embedded();
        assert_eq!(clean(&font, "Done 🎉\n now"), "Done now");
        assert!(draw(&font, "🎉", None, 1., (440, 500)).is_none());
    }

    #[test]
    fn a_full_card_stays_inside_the_surface() {
        let font = Font::embedded();
        let full = Card {
            title: "A long title ".repeat(9),
            text: "words ".repeat(90),
            rows: vec![("label ".repeat(20), "value ".repeat(20)); 8],
            items: vec!["item ".repeat(40); 8],
            bars: vec![("bar".into(), 3.5), ("zero".into(), 0.)],
        };
        let mut marks = Vec::new();
        assert!(card(&font, &full, 100., 540., &mut marks) <= 540.);
        for mark in &marks {
            let (x, end) = match mark {
                Mark::Box([x, _, w, _], ..) => (*x, x + w),
                Mark::Text(s, size, [x, _], _) => (*x, x + font.extents(s, *size).x_advance),
            };
            assert!(x >= 20. && end <= 420.5, "{x} {end}");
        }
    }
}
