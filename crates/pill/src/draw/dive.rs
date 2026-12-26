//! Dive's top-of-screen pearl. An orthographic sphere with a moving nacre
//! layer and concentric pressure waves. Animation is a function of elapsed
//! time and the incoming audio envelope, independent of display refresh rate.

use super::{clear_prefix, rounded, Frame, Renderer};
use crate::text::Font;
use serde::Deserialize;
use tiny_skia::{FillRule, IntRect, Paint, Pixmap, Transform};

pub const SIZE: (i32, i32) = (360, 154);
const CENTER: f32 = 48.;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Hidden,
    Idle,
    Listening,
    Thinking,
    Speaking,
    Attention,
    Done,
    Error,
}

#[derive(Deserialize)]
pub struct Cue {
    pub state: Phase,
    pub level: Option<f32>,
    pub label: Option<String>,
}

type Color = [f32; 3];
fn blend(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0., 1.);
    std::array::from_fn(|i| a[i] + t * (b[i] - a[i]))
}

impl Phase {
    fn tint(self) -> Color {
        match self {
            Self::Idle | Self::Hidden => [0.71, 0.84, 1.0],
            Self::Listening => [0.21, 0.97, 0.89],
            Self::Thinking => [0.70, 0.52, 1.0],
            Self::Speaking => [1.0, 0.50, 0.77],
            Self::Attention => [1.0, 0.76, 0.29],
            Self::Done => [0.23, 1.0, 0.61],
            Self::Error => [1.0, 0.29, 0.32],
        }
    }
}

#[derive(Default)]
pub struct Pearl {
    phase: Phase,
    tint: Color,
    time: f32,
    age: f32,
    level: f32,
    target: f32,
    since_level: f32,
    pub reduce_motion: bool,
    label: String,
    caption: Option<Pixmap>,
}

impl Pearl {
    pub fn visible(&self) -> bool {
        self.phase != Phase::Hidden
    }

    pub fn animates(&self) -> bool {
        !self.reduce_motion
            && self.visible()
            && (self.age < 2.
                || matches!(
                    self.phase,
                    Phase::Listening | Phase::Thinking | Phase::Speaking
                ))
    }

    /// True if this cue needs a new frame immediately. Level-only changes
    /// ride the next animation frame, or cost no draw under reduced motion.
    pub fn apply(&mut self, cue: Cue) -> bool {
        let changed = self.phase != cue.state;
        if cue.state == Phase::Hidden {
            *self = Self {
                reduce_motion: self.reduce_motion,
                ..Self::default()
            };
            return changed;
        }
        if !self.visible() || self.reduce_motion {
            self.tint = cue.state.tint();
        }
        if changed {
            self.phase = cue.state;
            self.age = 0.;
        }
        let label = cue.label.unwrap_or_default();
        let caption_changed = self.label != label;
        if caption_changed {
            self.label = label
                .chars()
                .take(200)
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            self.caption = None;
        }
        self.target =
            if self.reduce_motion || !matches!(cue.state, Phase::Listening | Phase::Speaking) {
                0.
            } else {
                cue.level.unwrap_or_default().clamp(0., 1.)
            };
        self.since_level = 0.;
        changed || caption_changed
    }

    pub fn step(&mut self, dt: f32) {
        if self.reduce_motion {
            return;
        }
        let dt = dt.clamp(0., 0.1);
        self.age += dt;
        self.since_level += dt;
        if self.since_level > 0.14 {
            self.target = 0.;
        }
        // Fast attack preserves consonants, slower release joins syllables.
        let rate = if self.target > self.level { 28. } else { 8. };
        self.level += (self.target - self.level) * (1. - (-dt * rate).exp());
        self.time += dt
            * (1.
                + self.level * 1.5
                + if self.phase == Phase::Thinking {
                    1.6
                } else {
                    0.
                });
        // All animation frequencies are integer multiples of 0.01 radians/s.
        self.time %= 100. * std::f32::consts::TAU;
        self.tint = blend(self.tint, self.phase.tint(), 1. - (-dt * 8.).exp());
    }

    pub fn preview(cue: Cue, time: f32, reduce_motion: bool) -> Self {
        let mut pearl = Self {
            reduce_motion,
            ..Self::default()
        };
        pearl.apply(cue);
        pearl.time = if reduce_motion { 0. } else { time };
        pearl.level = pearl.target;
        pearl.age = 2.;
        pearl
    }
}

/// Values shared by all the pixels in one frame.
struct Light {
    tint: Color,
    radius: f32,
    energy: f32,
    wave: f32,
    phase: f32,
    sun: (f32, f32),
    swell: (f32, f32),
    drift: f32,
}

impl Light {
    fn new(pearl: &Pearl) -> Self {
        let t = pearl.time;
        let energy = pearl.level.sqrt();
        let activity = match pearl.phase {
            Phase::Listening => 0.20,
            Phase::Speaking => 0.55,
            Phase::Thinking => 0.75,
            Phase::Attention | Phase::Error => 0.35,
            _ => 0.,
        };
        let wave = if pearl.reduce_motion {
            0.
        } else {
            (activity + energy * 0.9).min(1.)
        };
        let pulse = if pearl.reduce_motion {
            0.
        } else {
            (-pearl.age * 4.5).exp() * (pearl.age * 10.).sin()
        };
        Self {
            tint: pearl.tint,
            radius: 21. + energy * 5. + 2.6 * pulse + (t * 2.8).sin() * wave,
            energy,
            wave,
            phase: t * 1.8,
            sun: (
                (t * 0.62).sin() * 0.12 - 0.36,
                (t * 0.47).sin() * 0.08 - 0.49,
            ),
            swell: (t * 1.2).sin_cos(),
            drift: (t * 0.74).sin() * 0.59,
        }
    }

    // The projected normal (x, y, z) sets both the interference angle and
    // environmental reflections. Grazing angles have shorter bands of colour.
    fn shell(&self, x: f32, y: f32) -> Color {
        let z = (1. - x * x - y * y).max(0.).sqrt();
        let (sx, sy) = self.sun;
        let sun2 = (x - sx).powi(2) + (y - sy).powi(2) * 1.25;
        let tilt = self.drift + 0.32 * self.energy;
        let u = x + tilt * y;
        let v = y - tilt * x;
        let fold = (u * 2.9 + v + z * 3.4 + self.phase).sin();
        let interference = (z * 7.9 + v * 3.6 + fold * (1.3 + self.energy)).cos();
        let orient = (u * 2.4 - v * 1.35 + 0.7 * fold).sin();
        let nacre = blend([0.24, 0.93, 0.89], [1.0, 0.61, 0.83], 0.5 + orient * 0.55);
        let silk = blend(
            [0.57, 0.65, 0.99],
            [1.0, 0.98, 0.89],
            0.51 + interference * 0.54,
        );
        let mut base = blend(nacre, silk, 0.40 + 0.19 * interference);
        base = blend(
            base,
            self.tint,
            0.29 + 0.39 * (v + fold * 0.25) + self.energy * 0.09,
        );
        // Reflected sky and the darker sea underneath, separated by a soft
        // horizon. Bounce a little light back into the bottom of the pearl.
        let horizon = (y * 0.93 + x * 0.38) - z * 0.25;
        let shade = (0.25 + 0.60 * horizon).clamp(0., 1.);
        base = blend(base, [0.05, 0.09, 0.25], shade * 0.86);
        let bounce = (1. - ((horizon - 0.64) * 3.2).powi(2)).max(0.);
        base = blend(base, self.tint, bounce * 0.37);
        let rim = (1. - z).powi(3);
        let band = (1. - ((z - 0.34) * 9.).powi(2)).max(0.);
        base = blend(base, [1., 0.95, 1.], rim * 0.93 + band * 0.16);
        let key = (-sun2 * 3.8).exp();
        let glint = (-sun2 * 56.).exp();
        let side = (-((x - 0.65).powi(2) * 63. + (y + 0.21).powi(2) * 14.)).exp();
        blend(base, [1., 1., 1.], 0.78 * key + glint + 0.46 * side)
    }

    fn pixel(&self, x: f32, y: f32, scale: f32) -> [u8; 4] {
        let r = (x * x + y * y).sqrt();
        if r >= CENTER {
            return [0; 4];
        }
        let d = r - self.radius;
        let coverage = (0.5 - d * scale).clamp(0., 1.);
        if coverage >= 1. {
            return rgba(self.shell(x / self.radius, y / self.radius), 1.);
        }
        // Rotate two and three-lobed pressure waves in opposite directions.
        // Using the double- and triple-angle identities avoids atan2 per pixel.
        let (a, b) = (x / r, y / r);
        let (p, q) = self.swell;
        let c = a * a - b * b;
        let s = 2. * a * b;
        let w = c * p + s * q;
        let fan = (a * c - b * s) * q - (a * s + b * c) * p;
        let wave = self.wave;
        let width = (0.45 / scale).max(0.35);
        let contour = |offset: f32| (1. - ((d - offset).abs() - width) * scale).clamp(0., 1.);
        let first = contour(3.2 + wave * (1.8 * fan + 0.95 * w + 1.1));
        let second = contour(6. + wave * (2.5 * w - 2. * fan + 2.8));
        let glow = ((CENTER - r) / (CENTER - self.radius))
            .clamp(0., 1.)
            .powi(3);
        let flare =
            first * (0.62 + 0.30 * w) * (0.09 + 0.91 * wave) + second * wave * (0.39 + 0.26 * fan);
        let rim = blend(self.tint, [1., 1., 1.], 0.52 * flare);
        let alpha = (flare + glow * (0.27 + 0.29 * wave)).min(1.);
        if coverage == 0. {
            return rgba(rim, alpha);
        }
        let total = coverage + (1. - coverage) * alpha;
        rgba(
            blend(
                rim,
                self.shell(x / self.radius, y / self.radius),
                coverage / total,
            ),
            total,
        )
    }
}

fn rgba(rgb: Color, alpha: f32) -> [u8; 4] {
    let a = 255. * alpha;
    [
        (rgb[0] * a).round() as u8,
        (rgb[1] * a).round() as u8,
        (rgb[2] * a).round() as u8,
        a.round() as u8,
    ]
}

impl Renderer {
    pub fn render_dive(&mut self, pearl: &mut Pearl, size: (u32, u32)) -> Option<Frame<'_>> {
        if !pearl.visible() {
            return None;
        }
        let scale = size.0 as f32 / SIZE.0 as f32;
        let extent = (CENTER * scale).ceil() as u32;
        let inset = if pearl.label.is_empty() {
            (size.0 / 2).saturating_sub(extent)
        } else {
            0
        };
        let width = size.0 - 2 * inset;
        let height = if pearl.label.is_empty() {
            (2 * extent).min(size.1)
        } else {
            size.1
        };
        let rect = IntRect::from_xywh(inset as i32, 0, width, height)?;
        let frame = clear_prefix(&mut self.frame, width as usize * height as usize * 4);
        let light = Light::new(pearl);
        let left = (width / 2).saturating_sub(extent) as usize;
        for (row, data) in frame
            .chunks_exact_mut(4 * width as usize)
            .take((2 * extent) as usize)
            .enumerate()
        {
            let y = (row as f32 + 0.5) / scale - CENTER;
            for (col, pixel) in data
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
                .take(width as usize - left)
                .skip(left)
            {
                let x = (col as f32 + 0.5 - width as f32 / 2.) / scale;
                *pixel = light.pixel(x, y, scale);
            }
        }
        if !pearl.label.is_empty() {
            // A static caption is typeset and rasterised once, even when the
            // pearl above it is moving at the full display refresh rate.
            let top = (2 * extent).min(height);
            let h = height - top;
            if !pearl
                .caption
                .as_ref()
                .is_some_and(|p| p.width() == width && p.height() == h)
            {
                let mut out = Pixmap::new(width, h)?;
                caption(&mut out, &self.font, scale, &pearl.label);
                pearl.caption = Some(out);
            }
            frame[(top * width * 4) as usize..].copy_from_slice(pearl.caption.as_ref()?.data());
        }
        Some(Frame { rect, data: frame })
    }
}

const FONT: f32 = 13.;
const WIDTH: f32 = 318.;

fn wrap(font: &Font, text: &str) -> Vec<String> {
    let measure = |s: &str| font.extents(s, FONT).x_advance;
    let total = measure(text);
    if total <= WIDTH {
        return vec![text.to_owned()];
    }

    // Aim for balanced lines. Prefer a word boundary, falling back to a
    // character boundary for long unbroken words such as a file name.
    let mut split = 0;
    let mut best = f32::INFINITY;
    let mut width = 0.;
    let mut limit = text.len();
    for (i, c) in text.char_indices() {
        let distance = (width - total / 2.).abs();
        if c == ' ' && distance < best {
            split = i;
            best = distance;
        }
        width += measure(c.encode_utf8(&mut [0; 4]));
        if width > WIDTH {
            limit = i;
            break;
        }
    }
    if split == 0 || (measure(text[split..].trim_start()) > WIDTH && total <= WIDTH * 2.) {
        split = limit;
    }
    let mut second = text[split..].trim_start().to_owned();
    if measure(&second) > WIDTH {
        let limit = WIDTH - measure("…");
        let mut width = 0.;
        let end = second
            .char_indices()
            .find_map(|(i, c)| {
                width += measure(c.encode_utf8(&mut [0; 4]));
                (width > limit).then_some(i)
            })
            .unwrap_or(second.len());
        second.truncate(end);
        second.push('…');
    }
    vec![text[..split].to_owned(), second]
}

fn caption(out: &mut Pixmap, font: &Font, scale: f32, text: &str) {
    let center = SIZE.0 as f32 * 0.5;
    let lines = wrap(font, text);
    let width = lines
        .iter()
        .map(|line| font.extents(line, FONT).x_advance)
        .fold(0., f32::max)
        + 30.;
    let transform = Transform::from_scale(scale, scale);
    let mut paint = Paint::default();
    paint.set_color_rgba8(8, 26, 43, 242);
    let height = 17. * lines.len() as f32 + 18.;
    if let Some(path) = rounded(
        (center - width / 2.) as f64,
        0.,
        width as f64,
        height as f64,
        12.,
    ) {
        out.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
    paint.set_color_rgba8(242, 252, 255, 255);
    for (i, line) in lines.iter().enumerate() {
        let x = center - font.extents(line, FONT).x_advance / 2.;
        if let Some(path) = font.path(line, FONT, x, 22. + 17. * i as f32) {
            out.fill_path(&path, &paint, FillRule::Winding, transform, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Lines;

    fn cue(state: Phase, level: f32, label: &str) -> Cue {
        Cue {
            state,
            level: Some(level),
            label: Some(label.to_owned()),
        }
    }

    #[test]
    fn streams_dive_states_and_preserves_partial_json() {
        let mut lines = Lines::default();
        let data = b"{\"state\":\"idle\"}\n{\"state\":\"liste";
        let initial = lines.read_as::<Cue>(&mut &data[..]).messages;
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].state, Phase::Idle);
        let data = br#"ning","level":0.7}
{"state":"transcribing"}
{"state":"thinking"}
{"state":"speaking"}
{"state":"attention"}
{"state":"error"}
{"state":"done"}
{"state":"hidden"}
"#;
        // Dictation-only states such as transcribing must be skipped.
        let messages = lines.read_as::<Cue>(&mut &data[..]).messages;
        assert_eq!(messages[0].level, Some(0.7));
        assert_eq!(
            messages.iter().map(|m| m.state).collect::<Vec<_>>(),
            [
                Phase::Listening,
                Phase::Thinking,
                Phase::Speaking,
                Phase::Attention,
                Phase::Error,
                Phase::Done,
                Phase::Hidden,
            ]
        );
    }

    #[test]
    fn voice_attacks_quickly_and_decays_after_audio_stalls() {
        let mut p = Pearl::default();
        assert!(p.apply(cue(Phase::Listening, 0., "")));
        let radius = Light::new(&p).radius;
        assert!(!p.apply(cue(Phase::Listening, 5., "")));
        p.step(0.05);
        assert!(p.level > 0.7 && p.level < 1.);
        assert!(Light::new(&p).radius > radius + 3.);
        for _ in 0..15 {
            p.step(0.05);
        }
        assert!(p.level < 0.01);
        assert!(p.animates());
        p.apply(cue(Phase::Done, 1., ""));
        for _ in 0..24 {
            p.step(0.1);
        }
        assert!(!p.animates());
    }

    #[test]
    fn reduced_motion_skips_level_redraws_and_survives_hide_show() {
        let mut r = Renderer::new();
        let mut p = Pearl::preview(cue(Phase::Speaking, 0., "Reply"), 2., true);
        let size = (360, 154);
        let before = r.render_dive(&mut p, size).unwrap().data.to_vec();
        assert!(!p.apply(cue(Phase::Speaking, 1., "Reply")));
        p.step(0.1);
        assert!(!p.animates());
        assert_eq!(&before, r.render_dive(&mut p, size).unwrap().data);
        assert!(p.apply(cue(Phase::Hidden, 1., "Ignore")));
        assert!(p.caption.is_none() && p.label.is_empty());
        assert!(r.render_dive(&mut p, size).is_none());
        assert!(p.apply(cue(Phase::Idle, 0., "")));
        assert!(!p.animates());
        assert_eq!(r.render_dive(&mut p, size).unwrap().rect.height(), 96);
    }

    #[test]
    fn caption_wraps_words_and_ellipsizes_long_unicode() {
        let font = Font::embedded();
        let phrase = "All 12 tests passed. I’m still waiting for the transcript.";
        let lines = wrap(&font, phrase);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.join(" "), phrase);
        let lines = wrap(&font, &"é".repeat(200));
        assert!(lines[1].ends_with('…'));
        assert!(lines
            .iter()
            .all(|l| font.extents(l, FONT).x_advance <= WIDTH));
    }

    #[test]
    fn fractional_scales_keep_the_pearl_centered_and_premultiplied() {
        let mut r = Renderer::new();
        let mut p = Pearl::preview(cue(Phase::Listening, 1., ""), 0.6, false);
        for size in [(360, 154), (450, 193), (540, 231), (720, 308)] {
            let frame = r.render_dive(&mut p, size).unwrap();
            assert_eq!(frame.rect.left() + frame.rect.right(), size.0 as i32);
            assert!(frame.rect.width() < size.0 / 3 && frame.rect.height() < size.1);
            let pixels = frame.data.as_chunks::<4>().0;
            assert_eq!(pixels[0], [0; 4]);
            assert!(pixels.iter().any(|p| p[3] == 255));
            assert!(pixels
                .iter()
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
        }
    }
}
