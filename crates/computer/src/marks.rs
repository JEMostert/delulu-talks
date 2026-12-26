//! Rings, arrows and short labels over the real screen, to point something out.
//! They are only looked at. Clicks and keys go to the app underneath.

use delulu_pill::text::Font;
use serde::Deserialize;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

type At = (f64, f64);
const PAD: f32 = 14.;
const TEXT: f32 = 14.;
const CORAL: [u8; 4] = [255, 72, 84, 255];
const DARK: [u8; 4] = [12, 22, 40, 150];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// Left, top, width and height of what to circle.
    ring: Option<[f64; 4]>,
    /// From, to. The head is at the second point.
    arrow: Option<[f64; 4]>,
    #[serde(default)]
    text: String,
}

/// A mark in screen pixels.
pub(crate) struct Shape {
    ring: Option<Rect>,
    arrow: Option<[(f32, f32); 2]>,
    text: String,
}

impl Mark {
    pub(crate) fn place(
        &self,
        point: impl Fn(At) -> Result<At, String>,
        zoom: f64,
    ) -> Result<Shape, String> {
        let f = |(x, y): At| (x as f32, y as f32);
        let ring = self
            .ring
            .map(|[x, y, w, h]| {
                let (x, y) = f(point((x, y))?);
                let (w, h) = f((w * zoom, h * zoom));
                Rect::from_xywh(x, y, w, h)
                    .filter(|_| w >= 1. && h >= 1.)
                    .ok_or("A ring needs a width and a height.".to_string())
            })
            .transpose()?;
        let arrow = self
            .arrow
            .map(|[a, b, c, d]| Ok::<_, String>([f(point((a, b))?), f(point((c, d))?)]))
            .transpose()?;
        if ring.is_none() && arrow.is_none() {
            return Err("A mark needs a ring or an arrow.".into());
        }
        Ok(Shape {
            ring,
            arrow,
            text: self.text.chars().take(80).collect(),
        })
    }

    #[cfg(test)]
    fn ring(at: [f64; 4], text: &str) -> Self {
        Self {
            ring: Some(at),
            arrow: None,
            text: text.into(),
        }
    }
}

fn capsule(r: Rect, radius: f32) -> Option<Path> {
    let radius = radius.min(r.width() / 2.).min(r.height() / 2.);
    let k = radius * 0.5523;
    let (l, t, r, b) = (r.left(), r.top(), r.right(), r.bottom());
    let mut p = PathBuilder::new();
    p.move_to(l + radius, t);
    p.line_to(r - radius, t);
    p.cubic_to(r - radius + k, t, r, t + radius - k, r, t + radius);
    p.line_to(r, b - radius);
    p.cubic_to(r, b - radius + k, r - radius + k, b, r - radius, b);
    p.line_to(l + radius, b);
    p.cubic_to(l + radius - k, b, l, b - radius + k, l, b - radius);
    p.line_to(l, t + radius);
    p.cubic_to(l, t + radius - k, l + radius - k, t, l + radius, t);
    p.close();
    p.finish()
}

/// The marks as premultiplied ARGB at twice their size, with their left, top,
/// width and height on the screen.
pub(crate) fn draw(shapes: &[Shape], screen: At) -> Result<(Vec<u8>, [i32; 4]), String> {
    let font = Font::embedded();
    let (sw, sh) = (screen.0 as f32, screen.1 as f32);
    let mut lines: Vec<Path> = Vec::new();
    let mut labels: Vec<(Rect, String)> = Vec::new();
    let mut all: Option<Rect> = None;
    let mut cover = |r: Rect| all = Some(all.and_then(|a| a.join(&r)).unwrap_or(r));
    for s in shapes {
        // Labels go under what they describe, or above it at the bottom edge.
        let mut anchor = None;
        if let Some(r) = s.ring {
            let r = r.outset(6., 6.).ok_or("That ring is too small.")?;
            lines.extend(capsule(r, 22.));
            cover(r);
            anchor = Some(r);
        }
        if let Some([(ax, ay), (bx, by)]) = s.arrow {
            let angle = (by - ay).atan2(bx - ax);
            let wing = |turn: f32| {
                (
                    bx - 18. * (angle + turn).cos(),
                    by - 18. * (angle + turn).sin(),
                )
            };
            let (l, r) = (wing(0.5), wing(-0.5));
            let mut p = PathBuilder::new();
            p.move_to(ax, ay);
            p.line_to(bx, by);
            p.move_to(l.0, l.1);
            p.line_to(bx, by);
            p.line_to(r.0, r.1);
            let path = p.finish().ok_or("That arrow has no length.")?;
            cover(path.bounds());
            lines.push(path);
            anchor = anchor.or(Rect::from_xywh(ax, ay, 1., 1.));
        }
        let text: String = s.text.chars().filter(|c| font.has(*c)).collect();
        if let (Some(a), false) = (anchor, text.trim().is_empty()) {
            let w = font.extents(&text, TEXT).x_advance + 22.;
            let h = 28.;
            let mid = a.left() + a.width() / 2.;
            let x = (mid - w / 2.).min(sw - w - 6.).max(6.);
            let y = if a.bottom() + 10. + h < sh {
                a.bottom() + 10.
            } else {
                (a.top() - 10. - h).max(6.)
            };
            let r = Rect::from_xywh(x, y, w, h).ok_or("That label does not fit.")?;
            cover(r);
            labels.push((r, text));
        }
    }
    let r = all
        .and_then(|r| r.outset(PAD, PAD))
        .ok_or("Nothing to show.")?;
    let left = r.left().floor().max(0.);
    let top = r.top().floor().max(0.);
    let (w, h) = (
        (r.right().ceil().min(sw) - left) as i32,
        (r.bottom().ceil().min(sh) - top) as i32,
    );
    let mut pix = Pixmap::new(w as u32 * 2, h as u32 * 2).ok_or("Nothing to show.")?;
    let to = Transform::from_translate(-left, -top).post_scale(2., 2.);
    let color = |[r, g, b, a]: [u8; 4]| {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(r, g, b, a));
        p.anti_alias = true;
        p
    };
    // A dark edge keeps the marks readable on red and on white.
    for (width, ink) in [(8., DARK), (4., CORAL)] {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        for line in &lines {
            pix.stroke_path(line, &color(ink), &stroke, to, None);
        }
    }
    for (r, text) in &labels {
        if let Some(shape) = capsule(*r, 14.) {
            pix.fill_path(&shape, &color(CORAL), FillRule::Winding, to, None);
        }
        if let Some(words) = font.path(text, TEXT, r.left() + 11., r.top() + 19.) {
            pix.fill_path(&words, &color([255; 4]), FillRule::Winding, to, None);
        }
    }
    let argb = pix
        .pixels()
        .iter()
        .flat_map(|p| u32::from_be_bytes([p.alpha(), p.red(), p.green(), p.blue()]).to_ne_bytes())
        .collect();
    Ok((argb, [left as i32, top as i32, w, h]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_leaves_its_target_visible_and_stays_on_screen() {
        let shape = |at, text| Mark::ring(at, text).place(Ok, 1.).unwrap();
        let (image, [x, y, w, h]) = draw(
            &[shape([2., 700., 60., 40.], "Klik hier 🌊")],
            (1000., 760.),
        )
        .unwrap();
        assert!(x == 0 && y > 600 && y + h <= 760 && w < 200);
        assert_eq!(image.len() as i32, w * h * 16);
        let alpha = |px: i32, py: i32| {
            let at = ((py - y) * 2 * w * 2 + (px - x) * 2) as usize;
            u32::from_ne_bytes(image.as_chunks::<4>().0[at]) >> 24
        };
        assert_eq!(alpha(32, 720), 0);
        assert!(alpha(32, 694) > 200);
        assert!(Mark::ring([1., 1., 0., 4.], "").place(Ok, 1.).is_err());
    }
}
