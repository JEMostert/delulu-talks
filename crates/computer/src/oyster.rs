//! The pointer as the user sees it: an oyster that opens at its sharp tip, with
//! a curious pearl inside. It snaps shut on a click, holds on during a drag,
//! leaves a shimmering trail and blows bubbles while it types. It draws itself
//! at its own pace and never takes part in the input.

use std::{collections::VecDeque, f32::consts::TAU};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path,
    PathBuilder, Pixmap, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, Transform,
};

type At = (f32, f32);

/// The square it draws in, and where the tip is inside that square. There is
/// room on every side for the trail and the splash.
pub(crate) const SIZE: i32 = 220;
pub(crate) const TIP: i32 = 96;

const TRAIL: f32 = 0.42;
const NAVY: [u8; 4] = [13, 27, 58, 255];

/// What the hand is doing. Counters only go up, so no click is missed.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pose {
    pub at: (f64, f64),
    pub held: bool,
    pub taps: u32,
    pub keys: u32,
}

struct Bubble {
    at: At,
    drift: f32,
    size: f32,
    age: f32,
}

#[derive(Default)]
pub(crate) struct Oyster {
    pose: Pose,
    time: f32,
    /// Half the angle between the shells.
    open: f32,
    /// How fast it opens or closes, so that it overshoots a little.
    swing: f32,
    lean: f32,
    gaze: At,
    speed: At,
    trail: VecDeque<(f32, At)>,
    bubbles: Vec<Bubble>,
    splash: Vec<(f32, At)>,
    seed: u32,
    fade: f32,
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0., 1.)
}

/// Teal to violet to pink and back, as light moves over mother-of-pearl.
fn nacre(t: f32, alpha: f32) -> Color {
    const HUES: [[f32; 3]; 4] = [
        [0.24, 0.93, 0.88],
        [0.45, 0.66, 1.0],
        [0.80, 0.55, 1.0],
        [1.0, 0.62, 0.82],
    ];
    let t = t.rem_euclid(1.) * 4.;
    let (i, f) = (t as usize % 4, t.fract());
    let c: [f32; 3] = std::array::from_fn(|k| mix(HUES[i][k], HUES[(i + 1) % 4][k], f));
    Color::from_rgba(c[0], c[1], c[2], alpha.clamp(0., 1.)).unwrap_or(Color::TRANSPARENT)
}

fn fill(shader: Shader<'_>) -> Paint<'_> {
    Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    }
}
fn flat(c: [u8; 4]) -> Paint<'static> {
    fill(Shader::SolidColor(Color::from_rgba8(
        c[0], c[1], c[2], c[3],
    )))
}
fn line(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}
fn glow(at: At, r: f32, inner: Color, outer: Color) -> Option<Paint<'static>> {
    let p = Point::from_xy(at.0, at.1);
    RadialGradient::new(
        p,
        0.,
        p,
        r,
        vec![GradientStop::new(0., inner), GradientStop::new(1., outer)],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .map(fill)
}

/// One shell along the x axis, hinged at the origin. `side` is where it bulges.
fn shell(side: f32) -> Option<Path> {
    let mut p = PathBuilder::new();
    p.move_to(0., 0.);
    p.cubic_to(12., side * 1.5, 24., side * 12., 38., side * 17.);
    // The scalloped rim.
    p.cubic_to(46., side * 20., 52., side * 16., 51., side * 11.);
    p.cubic_to(59., side * 11., 62., side * 5., 57., side * 1.);
    p.cubic_to(62., side * -4., 57., side * -8., 50., side * -5.);
    p.cubic_to(36., side * -3., 16., side * -2., 0., 0.);
    p.close();
    p.finish()
}

fn ribs(side: f32) -> Option<Path> {
    let mut p = PathBuilder::new();
    for (x, y) in [(44., 13.), (50., 6.5), (51., 0.5)] {
        p.move_to(16., side * y * 0.22);
        p.quad_to(30., side * y * 0.62, x, side * y);
    }
    p.finish()
}

impl Oyster {
    pub(crate) fn new(pose: Pose) -> Self {
        Self {
            pose,
            seed: 7,
            ..Self::default()
        }
    }

    fn random(&mut self) -> f32 {
        self.seed = self
            .seed
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.seed >> 8) as f32 / (1 << 24) as f32
    }

    /// True while something moves that deserves the full frame rate.
    pub(crate) fn busy(&self) -> bool {
        self.trail.len() > 1
            || !self.splash.is_empty()
            || !self.bubbles.is_empty()
            || self.swing.abs() > 0.05
            || self.fade < 1.
    }

    fn bubble(&mut self, at: At) {
        if self.bubbles.len() < 14 {
            let (a, b) = (self.random(), self.random());
            self.bubbles.push(Bubble {
                at,
                drift: (a - 0.5) * 26.,
                size: 1.8 + b * 3.4,
                age: 0.,
            });
        }
    }

    pub(crate) fn step(&mut self, pose: Pose, dt: f32) {
        let dt = dt.clamp(0.001, 0.1);
        let old = std::mem::replace(&mut self.pose, pose);
        self.time += dt;
        self.fade = (self.fade + dt * 6.).min(1.);
        let (dx, dy) = ((pose.at.0 - old.at.0) as f32, (pose.at.1 - old.at.1) as f32);
        let ease = 1. - (-dt * 14.).exp();
        self.speed.0 = mix(self.speed.0, dx / dt, ease);
        self.speed.1 = mix(self.speed.1, dy / dt, ease);
        let pace = self.speed.0.hypot(self.speed.1);

        // Everything already drawn stays where it was on the screen.
        for at in self
            .trail
            .iter_mut()
            .map(|t| &mut t.1)
            .chain(self.bubbles.iter_mut().map(|b| &mut b.at))
            .chain(self.splash.iter_mut().map(|s| &mut s.1))
        {
            at.0 -= dx;
            at.1 -= dy;
        }
        for t in &mut self.trail {
            t.0 += dt;
        }
        if dx.hypot(dy) > 0.2 || self.trail.is_empty() {
            self.trail.push_front((0., (0., 0.)));
        }
        while self
            .trail
            .back()
            .is_some_and(|(age, at)| *age > TRAIL || at.0.hypot(at.1) > 88.)
        {
            self.trail.pop_back();
        }
        for b in &mut self.bubbles {
            b.age += dt;
            b.at.1 -= dt * (26. + b.size * 5.);
            b.at.0 += dt * b.drift * (b.age * 5.).cos();
        }
        self.bubbles.retain(|b| b.age < 1.1);
        for s in &mut self.splash {
            s.0 += dt;
        }
        self.splash.retain(|s| s.0 < 0.55);

        let mouth = self.mouth();
        if pose.taps != old.taps {
            self.splash.push((0., (0., 0.)));
            for _ in 0..3 {
                self.bubble(mouth);
            }
            // The shells meet at once, and spring open afterwards.
            self.open = 0.06;
            self.swing = 0.;
        }
        if pose.keys != old.keys && self.random() < 0.6 {
            self.bubble(mouth);
            self.swing -= 1.6;
        }
        if pose.held && pace > 60. && self.random() < dt * 9. {
            self.bubble((4., 4.));
        }

        let breath = 0.035 * (self.time * 2.4).sin();
        let want = if pose.held {
            0.1
        } else {
            0.40 + breath - (pace / 9000.).min(0.12)
        };
        self.swing += ((want - self.open) * 260. - self.swing * 19.) * dt;
        self.open = (self.open + self.swing * dt).clamp(0.04, 0.75);
        // It trails behind its tip like something with weight.
        let lean = ((self.speed.0 - self.speed.1) / 3600.).clamp(-0.32, 0.32);
        self.lean = mix(self.lean, lean, 1. - (-dt * 10.).exp());
        let look = if pace > 40. {
            (self.speed.0 / pace, self.speed.1 / pace)
        } else {
            // Watch the tip, and glance around now and then.
            let wander = (self.time * 0.7).sin() * 0.5;
            (-0.6 + wander, -0.6)
        };
        self.gaze.0 = mix(self.gaze.0, look.0, ease);
        self.gaze.1 = mix(self.gaze.1, look.1, ease);
    }

    fn turn(&self) -> f32 {
        TAU / 8. + self.lean
    }

    fn mouth(&self) -> At {
        let (s, c) = self.turn().sin_cos();
        (44. * c, 44. * s)
    }

    /// Premultiplied ARGB, twice [`SIZE`] on each side. `gone` runs from 0 to 1
    /// as it leaves.
    pub(crate) fn draw(&self, pix: &mut Pixmap, gone: f32) -> Option<()> {
        pix.fill(Color::TRANSPARENT);
        let k = pix.width() as f32 / SIZE as f32;
        let to = Transform::from_translate(TIP as f32, TIP as f32).post_scale(k, k);
        let show = self.fade * (1. - gone);
        self.draw_trail(pix, to, show);

        // Growing in and shrinking away happen around the tip.
        let size = mix(0.5, 1., self.fade) * (1. - gone * 0.6);
        let body = Transform::from_scale(size, size)
            .post_rotate(self.turn().to_degrees())
            .post_concat(to);
        let mouth = 41. + (self.open - 0.4) * 6.;
        let pulse = 0.5 + 0.5 * (self.time * 3.1).sin();
        let heat = if self.pose.held { 0.85 } else { 0.42 };
        let aura = nacre(self.time * 0.11, (heat + 0.1 * pulse) * show);
        pix.fill_path(
            &PathBuilder::from_circle(mouth, 0., 44.)?,
            &glow((mouth, 0.), 44., aura, nacre(self.time * 0.11, 0.))?,
            FillRule::Winding,
            body,
            None,
        );

        self.draw_shell(pix, body, -1., show)?;
        self.draw_pearl(pix, body, (mouth, 0.), show)?;
        self.draw_shell(pix, body, 1., show)?;

        // The exact point, always crisp.
        let tip = PathBuilder::from_circle(0., 0., 1.7)?;
        pix.fill_path(&tip, &flat([255; 4]), FillRule::Winding, to, None);
        self.draw_water(pix, to, show);
        Some(())
    }

    fn draw_trail(&self, pix: &mut Pixmap, to: Transform, show: f32) {
        for (i, w) in self.trail.iter().zip(self.trail.iter().skip(1)).enumerate() {
            let ((_, a), (age, b)) = w;
            let far = (b.0.hypot(b.1) / 88.).min(1.);
            let life = (1. - age / TRAIL).min(1. - far).max(0.);
            let mut p = PathBuilder::new();
            p.move_to(a.0, a.1);
            p.line_to(b.0, b.1);
            let Some(path) = p.finish() else { continue };
            for (width, alpha) in [(13., 0.13), (6., 0.55), (2., 0.9)] {
                let hue = self.time * 0.5 - i as f32 * 0.035;
                let mut paint = fill(Shader::SolidColor(nacre(hue, alpha * life * show)));
                paint.blend_mode = BlendMode::SourceOver;
                pix.stroke_path(&path, &paint, &line(0.4 + width * life), to, None);
            }
        }
    }

    fn draw_shell(&self, pix: &mut Pixmap, body: Transform, side: f32, show: f32) -> Option<()> {
        let to = Transform::from_rotate((self.open * side).to_degrees()).post_concat(body);
        let path = shell(side)?;
        let c = |r, g, b| Color::from_rgba8(r, g, b, (255. * show) as u8);
        // The far shell shows its shiny inside, the near one its outside.
        let stops = if side < 0. {
            vec![
                GradientStop::new(0., c(255, 255, 255)),
                GradientStop::new(0.45, c(255, 214, 236)),
                GradientStop::new(0.75, c(190, 178, 255)),
                GradientStop::new(1., c(120, 224, 232)),
            ]
        } else {
            vec![
                GradientStop::new(0., c(240, 255, 253)),
                GradientStop::new(0.35, c(64, 224, 216)),
                GradientStop::new(0.7, c(38, 130, 214)),
                GradientStop::new(1., c(92, 60, 190)),
            ]
        };
        let paint = fill(LinearGradient::new(
            Point::from_xy(0., 0.),
            Point::from_xy(58., side * 14.),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        )?);
        let mut edge = NAVY;
        edge[3] = (255. * show) as u8;
        pix.stroke_path(&path, &flat(edge), &line(4.2), to, None);
        pix.fill_path(&path, &paint, FillRule::Winding, to, None);
        let shine = if side < 0. { 110. } else { 150. };
        let rib = flat([255, 255, 255, (shine * show) as u8]);
        pix.stroke_path(&ribs(side)?, &rib, &line(1.3), to, None);
        Some(())
    }

    fn draw_pearl(&self, pix: &mut Pixmap, body: Transform, at: At, show: f32) -> Option<()> {
        let bob = (self.time * 2.4).sin() * 0.7;
        let (x, y) = (at.0, at.1 + bob);
        let r = 12.5;
        let ball = PathBuilder::from_circle(x, y, r)?;
        let mut edge = NAVY;
        edge[3] = (230. * show) as u8;
        pix.stroke_path(&ball, &flat(edge), &line(2.6), body, None);
        let sheen = self.time * 0.13;
        let c = |c: Color| c;
        let mut white = Color::WHITE;
        white.set_alpha(show);
        let light = Point::from_xy(x - 5., y + 4.);
        let nacreous = RadialGradient::new(
            light,
            0.,
            Point::from_xy(x, y),
            r * 1.25,
            vec![
                GradientStop::new(0., white),
                GradientStop::new(0.42, c(Color::from_rgba(1., 0.95, 0.99, show)?)),
                GradientStop::new(0.74, nacre(sheen, show)),
                GradientStop::new(1., nacre(sheen + 0.35, show)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        pix.fill_path(&ball, &fill(nacreous), FillRule::Winding, body, None);

        // The face stays upright on the screen while the shell turns.
        let turn = -self.turn();
        let face = Transform::from_rotate(turn.to_degrees())
            .post_translate(x, y)
            .post_concat(body);
        let blink = self.time.rem_euclid(3.7) < 0.13 || self.pose.held && self.open < 0.07;
        let ink = flat([24, 28, 62, (255. * show) as u8]);
        let (gx, gy) = (self.gaze.0 * 2.6, self.gaze.1 * 2.2);
        for side in [-1., 1.] {
            let (ex, ey) = (side * 3.9 + gx, gy - 0.6);
            if blink {
                let mut p = PathBuilder::new();
                p.move_to(ex - 1.8, ey);
                p.quad_to(ex, ey + 1.6, ex + 1.8, ey);
                pix.stroke_path(&p.finish()?, &ink, &line(1.4), face, None);
                continue;
            }
            let eye = PathBuilder::from_oval(Rect::from_xywh(ex - 1.8, ey - 2.5, 3.6, 5.)?)?;
            pix.fill_path(&eye, &ink, FillRule::Winding, face, None);
            let glint = PathBuilder::from_circle(ex + 0.5, ey - 1.1, 0.8)?;
            let white = flat([255, 255, 255, (255. * show) as u8]);
            pix.fill_path(&glint, &white, FillRule::Winding, face, None);
            let blush = PathBuilder::from_circle(ex + side * 2.4, ey + 3.9, 1.5)?;
            let pink = flat([255, 110, 160, (120. * show) as u8]);
            pix.fill_path(&blush, &pink, FillRule::Winding, face, None);
        }
        Some(())
    }

    fn draw_water(&self, pix: &mut Pixmap, to: Transform, show: f32) {
        for (age, at) in &self.splash {
            let t = age / 0.55;
            let grow = 1. - (1. - t).powi(3);
            let left = (1. - t).powf(1.4) * show;
            for (reach, width, hue) in [(38., 3.4, 0.), (24., 2.2, 0.6)] {
                if let Some(ring) = PathBuilder::from_circle(at.0, at.1, 3. + reach * grow) {
                    let paint = fill(Shader::SolidColor(nacre(self.time * 0.3 + hue, left)));
                    pix.stroke_path(&ring, &paint, &line(0.4 + width * (1. - t)), to, None);
                }
            }
            for i in 0..7 {
                let (s, c) = (i as f32 / 7. * TAU + 0.4).sin_cos();
                let far = 8. + 40. * grow;
                if let Some(drop) =
                    PathBuilder::from_circle(at.0 + c * far, at.1 + s * far, 0.3 + 2.4 * (1. - t))
                {
                    let paint = fill(Shader::SolidColor(nacre(i as f32 / 7., left)));
                    pix.fill_path(&drop, &paint, FillRule::Winding, to, None);
                }
            }
        }
        for b in &self.bubbles {
            let life = (1. - b.age / 1.1).max(0.).sqrt() * show;
            let r = b.size * (0.6 + b.age * 0.6).min(1.1);
            let Some(ball) = PathBuilder::from_circle(b.at.0, b.at.1, r) else {
                continue;
            };
            let inside = fill(Shader::SolidColor(nacre(0., 0.18 * life)));
            pix.fill_path(&ball, &inside, FillRule::Winding, to, None);
            let rim = fill(Shader::SolidColor(nacre(b.size, 0.9 * life)));
            pix.stroke_path(&ball, &rim, &line(1.1), to, None);
            if let Some(dot) =
                PathBuilder::from_circle(b.at.0 - r * 0.35, b.at.1 - r * 0.35, r * 0.24)
            {
                let white = flat([255, 255, 255, (230. * life) as u8]);
                pix.fill_path(&dot, &white, FillRule::Winding, to, None);
            }
        }
    }
}

/// Pixels in the order that Wayland's ARGB buffers use.
pub(crate) fn argb(pix: &Pixmap, out: &mut [u8]) {
    for (p, o) in pix.pixels().iter().zip(out.as_chunks_mut::<4>().0) {
        *o = u32::from_be_bytes([p.alpha(), p.red(), p.green(), p.blue()]).to_ne_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Pixmap {
        Pixmap::new(SIZE as u32 * 2, SIZE as u32 * 2).unwrap()
    }

    fn settle(o: &mut Oyster, pose: Pose, seconds: f32) {
        for _ in 0..(seconds * 60.) as u32 {
            o.step(pose, 1. / 60.);
        }
    }

    #[test]
    fn the_tip_is_the_point_that_gets_clicked() {
        let mut o = Oyster::new(Pose::default());
        settle(&mut o, Pose::default(), 1.);
        let mut pix = canvas();
        o.draw(&mut pix, 0.).unwrap();
        let alpha = |x: i32, y: i32| pix.pixel((x * 2) as u32, (y * 2) as u32).unwrap().alpha();
        assert_eq!(alpha(TIP, TIP), 255);
        // Nothing solid lies above or left of the point.
        for d in 6..60 {
            assert!(alpha(TIP - d, TIP) < 60 && alpha(TIP, TIP - d) < 60, "{d}");
        }
        assert!(alpha(TIP + 29, TIP + 29) == 255);
    }

    #[test]
    fn it_snaps_shut_on_a_click_and_opens_again() {
        let mut o = Oyster::new(Pose::default());
        settle(&mut o, Pose::default(), 1.);
        assert!(o.open > 0.3 && o.splash.is_empty());
        let click = Pose {
            taps: 1,
            ..Pose::default()
        };
        o.step(click, 1. / 60.);
        assert!(o.open < 0.2 && o.splash.len() == 1);
        settle(&mut o, click, 1.5);
        assert!(o.open > 0.3 && o.splash.is_empty() && o.bubbles.is_empty());
    }

    #[test]
    fn everything_it_leaves_behind_stays_in_place_and_fades() {
        let mut o = Oyster::new(Pose::default());
        let mut pose = Pose {
            held: true,
            ..Pose::default()
        };
        for i in 0..30 {
            pose.at.0 = f64::from(i) * 5.;
            o.step(pose, 1. / 60.);
        }
        assert!(o.trail.len() > 8 && o.trail.back().unwrap().1 .0 < -50.);
        settle(&mut o, pose, 1.5);
        assert!(o.trail.len() <= 1);
    }

    /// `OYSTER_FRAMES=dir cargo test -p delulu-computer frames -- --ignored`
    #[test]
    #[ignore = "writes a film strip to look at"]
    fn frames() {
        let dir = std::path::PathBuf::from(std::env::var("OYSTER_FRAMES").unwrap());
        let mut o = Oyster::new(Pose::default());
        let mut pose = Pose::default();
        let mut pix = canvas();
        for i in 0..240 {
            let t = i as f32 / 60.;
            pose.held = (1.6..2.9).contains(&t);
            if i == 72 || i == 96 {
                pose.taps += 1;
            }
            if (180..220).contains(&i) && i % 5 == 0 {
                pose.keys += 1;
            }
            if t < 0.6 || pose.held {
                pose.at.0 = f64::from((t * 5.).sin() * 140.);
                pose.at.1 = f64::from((t * 7.).cos() * 90.);
            }
            o.step(pose, 1. / 60.);
            o.draw(&mut pix, ((t - 3.8) / 0.18).clamp(0., 1.)).unwrap();
            let mut raw = vec![0; pix.data().len()];
            argb(&pix, &mut raw);
            let mut file = std::fs::File::create(dir.join(format!("{i:03}.png"))).unwrap();
            let mut e = png::Encoder::new(&mut file, pix.width(), pix.height());
            e.set_color(png::ColorType::Rgba);
            let data: Vec<u8> = pix
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.red(), c.green(), c.blue(), c.alpha()]
                })
                .collect();
            e.write_header().unwrap().write_image_data(&data).unwrap();
        }
    }
}
