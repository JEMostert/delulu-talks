//! Render native Dive previews without opening a display.
use delulu_pill::draw::{
    dive::{Cue, Pearl, Phase, SIZE},
    Renderer,
};
use std::path::Path;
use tiny_skia::Pixmap;

fn image(r: &mut Renderer, pearl: &mut Pearl, scale: f32, out: &Path) -> i32 {
    let w = (SIZE.0 as f32 * scale).round() as u32;
    let h = (SIZE.1 as f32 * scale).round() as u32;
    let Some(mut pix) = Pixmap::new(w, h) else {
        return 1;
    };
    if let Some(frame) = r.render_dive(pearl, (w, h)) {
        let stride = frame.rect.width() as usize * 4;
        for (row, data) in frame.data.chunks_exact(stride).enumerate() {
            let start = (row * w as usize + frame.rect.x() as usize) * 4;
            pix.data_mut()[start..start + stride].copy_from_slice(data);
        }
    }
    match pix.save_png(out) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("dive: {e}");
            1
        }
    }
}
pub fn render(args: &[String], reduce: bool) -> i32 {
    let [state, level, label, out, ..] = args else {
        return 2;
    };
    let Ok(state) = serde_json::from_value::<Phase>(serde_json::Value::String(state.clone()))
    else {
        return 2;
    };
    let Ok(level) = level.parse::<f32>() else {
        return 2;
    };
    let scale = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(2.);
    let time: f32 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(1.);
    if !(0.5..=12.).contains(&scale) || !level.is_finite() || !time.is_finite() {
        return 2;
    }
    let cue = Cue {
        drawing: None,
        state,
        level: Some(level),
        label: (label != "-").then(|| label.clone()),
        card: match args.get(6).map(|json| serde_json::from_str(json)) {
            Some(Ok(card)) => Some(card),
            Some(Err(_)) => return 2,
            None => None,
        },
    };
    let mut pearl = Pearl::preview(cue, time, reduce);
    image(&mut Renderer::new(), &mut pearl, scale, Path::new(out))
}

pub fn demo(args: &[String], reduce: bool) -> i32 {
    let Some(out) = args.first() else {
        return 2;
    };
    let fps: f32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30.);
    if !(1.0..=120.).contains(&fps) {
        return 2;
    }
    let out = Path::new(out);
    if std::fs::create_dir_all(out).is_err() {
        return 1;
    }
    let mut r = Renderer::new();
    let mut pearl = Pearl::default();
    pearl.reduce_motion = reduce;
    for i in 0..(fps * 8.).round() as u32 {
        let t = i as f32 / fps;
        let level =
            (0.45 + 0.29 * (t * 12.).sin() + 0.22 * (t * 24.).sin() + 0.13 * (t * 8.).cos())
                .max(0.);
        let state = match t {
            ..1.0 => Phase::Idle,
            ..3.5 => Phase::Listening,
            ..4.2 => Phase::Thinking,
            ..5.4 => Phase::Working,
            ..7.0 => Phase::Speaking,
            _ => Phase::Done,
        };
        pearl.apply(Cue {
            drawing: None,
            state,
            level: Some(level),
            label: None,
            card: None,
        });
        pearl.step(1. / fps);
        if image(&mut r, &mut pearl, 2., &out.join(format!("{i:04}.png"))) != 0 {
            return 1;
        }
    }
    0
}
