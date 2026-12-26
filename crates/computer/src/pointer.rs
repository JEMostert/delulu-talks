//! Dive's visible hand: a real pointer and keyboard on the user's own desktop.
//!
//! It follows the way Computer Artist worked. Look at one window, act on points
//! in that picture, look again. Input goes through Niri's virtual pointer, so any
//! app receives it as an ordinary mouse, and an oyster with a sharp tip shows
//! where it is. The seat is shared with the user, who always wins: moving the
//! mouse or switching windows makes the hand let go of whatever it holds.

use crate::{
    capture,
    marks::{self, Mark},
    navigate::ask,
    niri::connect,
    oyster::{self, Oyster, Pose},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::{
    fs::{memfd_create, MemfdFlags},
    net::{sockopt::socket_peercred, UCred},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::fs::FileExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, TryLockError,
    },
    time::{Duration, Instant},
};
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry,
        wl_seat, wl_shm, wl_shm_pool, wl_surface,
    },
    Connection, Dispatch, EventQueue, QueueHandle,
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as Screens,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{
            self as cursor, ExtImageCopyCaptureCursorSessionV1 as Cursor,
        },
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1 as Copy,
    },
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Keyboards,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
};
use wayland_protocols_wlr::{
    layer_shell::v1::client::{
        zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1 as Shell},
        zwlr_layer_surface_v1::{
            self as layer, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1 as Surface,
        },
    },
    virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Pointers,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
    },
};

type Result<T> = std::result::Result<T, String>;
type At = (f64, f64);

/// The longest side of a picture. Models shrink larger ones, which would move
/// every point they read from it.
const LONGEST: f64 = 1500.;
const TICK: Duration = Duration::from_millis(8);
/// The longest one drag request may take, however long its lines are.
const DRAG: f64 = 50.;
const STOPPED: &str = "Stopped.";
const TAKEN: &str = "The user moved the mouse, so the pointer let go.";

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    Look {
        window: Option<u64>,
    },
    Move {
        x: f64,
        y: f64,
    },
    Click {
        x: f64,
        y: f64,
        #[serde(default)]
        button: Button,
        #[serde(default = "one")]
        count: u32,
    },
    Drag {
        strokes: Vec<Vec<At>>,
    },
    Scroll {
        x: f64,
        y: f64,
        /// Wheel clicks. Positive is down.
        clicks: i32,
    },
    Type {
        text: String,
    },
    Key {
        keys: String,
    },
    /// Point something out to the user without touching the mouse.
    Mark {
        marks: Vec<Mark>,
    },
}
fn one() -> u32 {
    1
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

/// Where the target window is on its screen, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    window: u64,
    output: String,
    screen: (f64, f64),
    /// Left, top, width and height within the screen.
    rect: [f64; 4],
}

impl Place {
    fn scale(&self) -> f64 {
        (LONGEST / self.rect[2].max(self.rect[3])).min(1.)
    }
    fn picture(&self) -> (u32, u32) {
        let k = self.scale();
        (
            (self.rect[2] * k).round().max(1.) as u32,
            (self.rect[3] * k).round().max(1.) as u32,
        )
    }
    /// A point in the picture, as one on the screen.
    fn point(&self, (x, y): At) -> Result<At> {
        let (w, h) = self.picture();
        if !(0. ..f64::from(w)).contains(&x) || !(0. ..f64::from(h)).contains(&y) {
            return Err(format!(
                "{x},{y} is outside the picture, which is {w} by {h}."
            ));
        }
        let k = self.scale();
        let at = (self.rect[0] + x / k, self.rect[1] + y / k);
        if !(0. ..self.screen.0).contains(&at.0) || !(0. ..self.screen.1).contains(&at.1) {
            return Err(format!("{x},{y} is off the edge of the screen."));
        }
        Ok(at)
    }
}

fn find(windows: &Value, workspaces: &Value, outputs: &Value, id: Option<u64>) -> Result<Place> {
    let w = windows["Windows"]
        .as_array()
        .and_then(|all| all.iter().find(|w| w["is_focused"] == true))
        .ok_or("No window is in front. Switch to one first.")?;
    let window = w["id"].as_u64().ok_or("Niri did not name the window.")?;
    if id.is_some_and(|id| id != window) {
        return Err("Another window is in front now.".into());
    }
    let output = workspaces["Workspaces"]
        .as_array()
        .and_then(|all| all.iter().find(|s| s["id"] == w["workspace_id"]))
        .and_then(|s| s["output"].as_str())
        .ok_or("That window is not on a screen.")?;
    let logical = &outputs["Outputs"][output]["logical"];
    let pair = |v: &Value| Some((v[0].as_f64()?, v[1].as_f64()?));
    let layout = &w["layout"];
    let place = || {
        let tile = pair(&layout["tile_pos_in_workspace_view"])?;
        let inner = pair(&layout["window_offset_in_tile"])?;
        let size = pair(&layout["window_size"])?;
        Some(Place {
            window,
            output: output.into(),
            screen: (logical["width"].as_f64()?, logical["height"].as_f64()?),
            rect: [tile.0 + inner.0, tile.1 + inner.1, size.0, size.1],
        })
    };
    place()
        .filter(|p| p.rect[2] >= 1. && p.rect[3] >= 1.)
        .ok_or_else(|| "Niri did not say where that window is.".into())
}

fn locate(id: Option<u64>) -> Result<Place> {
    if ask(&json!("OverviewState"))?["OverviewState"]["is_open"] == true {
        return Err("Niri's overview is open. Close it first.".into());
    }
    find(
        &ask(&json!("Windows"))?,
        &ask(&json!("Workspaces"))?,
        &ask(&json!("Outputs"))?,
        id,
    )
}

/// Windows slide when the focus changes. Wait until this one stands still.
fn steady(id: Option<u64>) -> Result<Place> {
    let mut last = locate(id)?;
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(70));
        let now = locate(id)?;
        if now == last {
            return Ok(now);
        }
        last = now;
    }
    Err("The window keeps moving.".into())
}

fn niri() -> io::Result<UCred> {
    let path = std::env::var_os("NIRI_SOCKET")
        .ok_or_else(|| io::Error::other("The pointer needs a running Niri session."))?;
    Ok(socket_peercred(&connect(&PathBuf::from(path))?)?)
}

/// One window cut from its screen and scaled so that a point in the picture has
/// a fixed place on that screen. Averages the pixels behind each one.
fn crop(pixels: &[u8], (sw, sh): (u32, u32), place: &Place) -> Vec<u8> {
    let (w, h) = place.picture();
    let zoom = f64::from(sw) / place.screen.0;
    let step = (
        place.rect[2] * zoom / f64::from(w),
        place.rect[3] * zoom / f64::from(h),
    );
    let span = |start: f64, step: f64, i: u32, end: u32| {
        let a = (start * zoom + step * f64::from(i)).round().max(0.);
        let b = (start * zoom + step * f64::from(i + 1)).round().max(a + 1.);
        (a as usize)..(b as usize).min(end as usize)
    };
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let rows = span(place.rect[1], step.1, y, sh);
        for x in 0..w {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for row in rows.clone() {
                for col in span(place.rect[0], step.0, x, sw) {
                    let at = (row * sw as usize + col) * 4;
                    let p = u32::from_ne_bytes(pixels[at..at + 4].try_into().unwrap());
                    let [_, r, g, b] = p.to_be_bytes();
                    sum = [
                        sum[0] + u32::from(r),
                        sum[1] + u32::from(g),
                        sum[2] + u32::from(b),
                    ];
                    n += 1;
                }
            }
            rgb.extend(sum.map(|v| (v / n.max(1)) as u8));
        }
    }
    rgb
}

fn png(rgb: &[u8], (w, h): (u32, u32)) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut e| e.write_image_data(rgb))
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// How far a point is from the line between two others.
fn gap(p: At, a: At, b: At) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len == 0. {
        0.
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0., 1.)
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Compares where the cursor is with where the hand has been putting it. The
/// difference is the user's own mouse. A knock on the desk is forgiven.
#[derive(Default)]
struct Watch {
    sent: VecDeque<At>,
    strain: f64,
}
impl Watch {
    fn sent(&mut self, at: At) {
        self.sent.push_back(at);
        if self.sent.len() > 60 {
            self.sent.pop_front();
        }
    }
    fn seen(&mut self, at: At) {
        let sent = self.sent.make_contiguous();
        let away = sent
            .windows(2)
            .map(|w| gap(at, w[0], w[1]))
            .chain(sent.last().map(|&p| gap(at, p, p)))
            .fold(f64::INFINITY, f64::min);
        if away.is_finite() && away > 3. {
            self.strain += away;
        }
    }
    fn taken(&self) -> bool {
        self.strain > 45.
    }
}

#[derive(Default)]
struct State {
    names: HashMap<String, wl_output::WlOutput>,
    cursor: Option<At>,
    moved: Option<Instant>,
    /// Physical pixels per logical one, for cursor reports.
    zoom: f64,
    flip: Option<f64>,
    watch: Watch,
    closed: bool,
}

/// One connection, alive while Dive works on a screen. Dropping it removes the
/// oyster, and Niri releases anything that was still held.
struct Hand {
    place: Place,
    at: At,
    held: bool,
    pointer: Pointer,
    keyboard: Keyboard,
    show: Show,
    marks: Option<(wl_surface::WlSurface, Surface)>,
    output: wl_output::WlOutput,
    compositor: wl_compositor::WlCompositor,
    shell: Shell,
    shm: wl_shm::WlShm,
    began: Instant,
    checked: Instant,
    state: State,
    queue: EventQueue<State>,
}

fn wl(e: impl std::fmt::Display) -> String {
    format!("Niri closed the pointer: {e}")
}

/// Ask every screen for its name.
fn outputs(globals: &GlobalList, qh: &QueueHandle<State>) {
    for g in globals.contents().clone_list() {
        if g.interface == "wl_output" && g.version >= 4 {
            globals
                .registry()
                .bind::<wl_output::WlOutput, _, _>(g.name, 4, qh, ());
        }
    }
}

/// A see-through surface over everything that never takes a click or a key.
fn overlay(
    compositor: &wl_compositor::WlCompositor,
    shell: &Shell,
    output: &wl_output::WlOutput,
    size: (i32, i32),
    qh: &QueueHandle<State>,
) -> (wl_surface::WlSurface, Surface) {
    let surface = compositor.create_surface(qh, ());
    let none = compositor.create_region(qh, ());
    surface.set_input_region(Some(&none));
    surface.set_buffer_scale(2);
    let layer = shell.get_layer_surface(
        &surface,
        Some(output),
        Layer::Overlay,
        "delulu-pointer".into(),
        qh,
        (),
    );
    layer.set_size(size.0 as u32, size.1 as u32);
    layer.set_anchor(Anchor::Top | Anchor::Left);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    (surface, layer)
}

fn shared(bytes: &[u8]) -> Result<File> {
    let mut file =
        File::from(memfd_create("delulu-pointer", MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?);
    file.write_all(bytes).map_err(|e| e.to_string())?;
    Ok(file)
}

impl Hand {
    fn new(place: Place) -> Result<Self> {
        let conn = Connection::connect_to_env().map_err(wl)?;
        if socket_peercred(&conn).map_err(wl)? != niri().map_err(|e| e.to_string())? {
            return Err("Niri and Wayland belong to different sessions.".into());
        }
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(wl)?;
        let qh = queue.handle();
        const OLD: &str = "This Niri version does not offer a virtual pointer.";
        let missing = |_| OLD.to_string();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        let pointers: Pointers = globals.bind(&qh, 2..=2, ()).map_err(missing)?;
        let keyboards: Keyboards = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        let shell: Shell = globals.bind(&qh, 1..=4, ()).map_err(missing)?;
        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 3..=4, ()).map_err(missing)?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        let screens: Screens = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        let copy: Copy = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
        outputs(&globals, &qh);
        let mut state = State {
            zoom: 1.,
            ..State::default()
        };
        queue.roundtrip(&mut state).map_err(wl)?;
        let output = state.names.get(&place.output).cloned();
        let output = output.ok_or("That screen is no longer connected.")?;
        let outputs = ask(&json!("Outputs"))?;
        let logical = &outputs["Outputs"][&place.output]["logical"];
        state.zoom = logical["scale"].as_f64().unwrap_or(1.);
        // Input follows the screen's own orientation, and a nested Niri is upside
        // down. Turned monitors would need more, here and in the picture.
        match logical["transform"].as_str() {
            Some("Flipped180") => state.flip = Some(place.screen.1),
            Some("Normal") | None => {}
            _ => return Err("The pointer does not work on a rotated screen yet.".into()),
        }
        // Position only. The session never asks for the cursor's picture.
        let source = screens.create_source(&output, &qh, ());
        copy.create_pointer_cursor_session(&source, &seat.get_pointer(&qh, ()), &qh, ());

        let pointer =
            pointers.create_virtual_pointer_with_output(Some(&seat), Some(&output), &qh, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &qh, ());

        queue.roundtrip(&mut state).map_err(wl)?;
        queue.roundtrip(&mut state).map_err(wl)?;

        let r = place.rect;
        let at = state.cursor.unwrap_or((r[0] + r[2] / 2., r[1] + r[3] / 2.));
        let now = Instant::now();
        Ok(Self {
            show: Show::start(&place.output, at)?,
            place,
            at,
            held: false,
            pointer,
            keyboard,
            marks: None,
            output,
            compositor,
            shell,
            shm,
            began: now,
            checked: now,
            state,
            queue,
        })
    }

    /// Fill a surface with a picture drawn at twice its size.
    fn paint(&self, surface: &wl_surface::WlSurface, argb: &[u8], size: (i32, i32)) -> Result<()> {
        let qh = self.queue.handle();
        let (w, h) = (size.0 * 2, size.1 * 2);
        let image = shared(argb)?;
        let pool = self.shm.create_pool(image.as_fd(), w * h * 4, &qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
        Ok(())
    }

    fn unmark(&mut self) {
        if let Some((surface, layer)) = self.marks.take() {
            layer.destroy();
            surface.destroy();
        }
    }

    fn mark(&mut self, marks: &[Mark]) -> Result<()> {
        if marks.is_empty() || marks.len() > 12 {
            return Err("Show 1 to 12 marks at a time.".into());
        }
        let place = &self.place;
        let shapes = marks
            .iter()
            .map(|m| m.place(|p| place.point(p), 1. / place.scale()))
            .collect::<Result<Vec<_>>>()?;
        let (image, [x, y, w, h]) = marks::draw(&shapes, place.screen)?;
        self.unmark();
        let qh = self.queue.handle();
        let (surface, layer) = overlay(&self.compositor, &self.shell, &self.output, (w, h), &qh);
        layer.set_margin(y, 0, 0, x);
        surface.commit();
        for _ in 0..2 {
            self.queue.roundtrip(&mut self.state).map_err(wl)?;
        }
        self.paint(&surface, &image, (w, h))?;
        self.marks = Some((surface, layer));
        self.queue.roundtrip(&mut self.state).map_err(wl)?;
        Ok(())
    }

    fn time(&self) -> u32 {
        self.began.elapsed().as_millis() as u32
    }

    fn put(&mut self, at: At) {
        self.at = at;
        self.state.watch.sent(at);
        let fixed = |v: f64| (v * 256.).round().max(0.) as u32;
        self.pointer.motion_absolute(
            self.time(),
            fixed(at.0),
            fixed(self.state.flip.map_or(at.1, |h| h - at.1)),
            fixed(self.place.screen.0),
            fixed(self.place.screen.1),
        );
        self.pointer.frame();
        self.show.pose().at = at;
    }

    fn press(&mut self, code: u32, down: bool) {
        use wl_pointer::ButtonState::{Pressed, Released};
        self.held = down;
        let mut pose = self.show.pose();
        pose.held = down;
        pose.taps += u32::from(down);
        drop(pose);
        self.pointer
            .button(self.time(), code, if down { Pressed } else { Released });
        self.pointer.frame();
    }

    /// Let time pass while watching for a stop, the user's mouse and the focus.
    fn wait(&mut self, time: Duration, stop: &dyn Fn() -> bool) -> Result<()> {
        let end = Instant::now() + time;
        loop {
            self.queue.roundtrip(&mut self.state).map_err(wl)?;
            if stop() {
                return Err(STOPPED.into());
            }
            if self.state.closed {
                return Err("The screen changed.".into());
            }
            if self.state.watch.taken() {
                return Err(TAKEN.into());
            }
            if self.checked.elapsed() > Duration::from_millis(150) {
                self.checked = Instant::now();
                if locate(Some(self.place.window))? != self.place {
                    return Err("The window moved. Look again before going on.".into());
                }
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(TICK));
        }
    }

    /// Straight to a point, slowing down on arrival as a hand does.
    fn glide(&mut self, to: At, stop: &dyn Fn() -> bool) -> Result<()> {
        let from = self.at;
        let far = (to.0 - from.0).hypot(to.1 - from.1);
        let time = if far < 2. {
            0.
        } else {
            (0.12 + far / 2600.).min(0.55)
        };
        let began = Instant::now();
        loop {
            let t = if time == 0. {
                1.
            } else {
                (began.elapsed().as_secs_f64() / time).min(1.)
            };
            let e = 1. - (1. - t).powi(3);
            self.put((from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e));
            self.wait(TICK, stop)?;
            if t >= 1. {
                return self.wait(Duration::from_millis(16), stop);
            }
        }
    }

    /// Paint apps smooth a line by letting it lag behind the pointer. A few
    /// tiny movements on the spot let it catch up, so corners and ends meet.
    fn settle(&mut self, times: u32, stop: &dyn Fn() -> bool) -> Result<()> {
        let at = self.at;
        for i in 0..times {
            let nudge = if i % 2 == 0 { 0.5 } else { 0. };
            self.put((at.0 + nudge, at.1));
            self.wait(TICK, stop)?;
        }
        self.put(at);
        self.wait(TICK, stop)
    }

    fn stroke(&mut self, points: &[At], speed: f64, stop: &dyn Fn() -> bool) -> Result<()> {
        self.glide(points[0], stop)?;
        self.press(LEFT, true);
        self.wait(Duration::from_millis(24), stop)?;
        for (n, pair) in points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            if n > 0 && sharp(points[n - 1], a, b) {
                self.settle(5, stop)?;
            }
            let far = (b.0 - a.0).hypot(b.1 - a.1);
            let steps = (far / (speed * TICK.as_secs_f64())).ceil().max(1.) as u32;
            for i in 1..=steps {
                let t = f64::from(i) / f64::from(steps);
                self.put((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
                self.wait(TICK, stop)?;
            }
        }
        if points.len() > 1 {
            self.settle(8, stop)?;
        }
        self.wait(Duration::from_millis(20), stop)?;
        self.press(LEFT, false);
        self.wait(TICK, stop)
    }

    fn keymap(&self, extra: &[char]) -> Result<()> {
        let mut keys = String::new();
        for (i, c) in extra.iter().enumerate() {
            keys += &format!(
                "replace key <FK{}> {{ [ U{:04X} ] }}; ",
                SPARE_NAME + i as u32,
                *c as u32
            );
        }
        let map = format!(
            "xkb_keymap {{ xkb_keycodes {{ include \"evdev+aliases(qwerty)\" }}; \
             xkb_types {{ include \"complete\" }}; xkb_compatibility {{ include \"complete\" }}; \
             xkb_symbols {{ include \"pc+us\" {keys}}}; }};\0"
        );
        let file = shared(map.as_bytes())?;
        self.keyboard.keymap(
            wl_keyboard::KeymapFormat::XkbV1 as u32,
            file.as_fd(),
            map.len() as u32,
        );
        Ok(())
    }

    /// Everything pressed here is released in the same batch.
    fn chord(&mut self, codes: &[u32], stop: &dyn Fn() -> bool) -> Result<()> {
        use wl_keyboard::KeyState::{Pressed, Released};
        self.show.pose().keys += 1;
        for &code in codes {
            self.keyboard.key(self.time(), code, Pressed as u32);
        }
        for &code in codes.iter().rev() {
            self.keyboard.key(self.time(), code, Released as u32);
        }
        self.wait(Duration::from_millis(12), stop)
    }

    fn write(&mut self, text: &str, stop: &dyn Fn() -> bool) -> Result<()> {
        let mut extra: Vec<char> = Vec::new();
        self.keymap(&extra)?;
        for c in text.chars() {
            if let Some(codes) = typed(c) {
                if matches!(c, '\n' | '\t') {
                    // Fields that suggest an ending need a moment to catch up,
                    // or this would accept an earlier suggestion.
                    self.wait(Duration::from_millis(300), stop)?;
                }
                self.chord(&codes, stop)?;
                continue;
            }
            let i = match extra.iter().position(|e| *e == c) {
                Some(i) => i,
                None => {
                    if extra.len() == SPARE.len() {
                        extra.clear();
                    }
                    extra.push(c);
                    self.keymap(&extra)?;
                    self.wait(Duration::from_millis(30), stop)?;
                    extra.len() - 1
                }
            };
            self.chord(&[SPARE.start + i as u32], stop)?;
        }
        Ok(())
    }

    fn act(&mut self, act: &Act, stop: &dyn Fn() -> bool) -> Result<()> {
        if let Act::Mark { marks } = act {
            return self.mark(marks);
        }
        self.unmark();
        // The user may be busy with the mouse. Wait for a pause instead of
        // pulling it away.
        let patience = Instant::now();
        loop {
            self.queue.roundtrip(&mut self.state).map_err(wl)?;
            if self
                .state
                .moved
                .is_none_or(|t| t.elapsed() > Duration::from_millis(700))
            {
                break;
            }
            if stop() {
                return Err(STOPPED.into());
            }
            if patience.elapsed() > Duration::from_secs(12) {
                return Err("The user is using the mouse. Wait a moment, then look again.".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.state.watch = Watch::default();
        self.state.watch.sent(self.at);
        // The first motion pulls the shared cursor to the oyster. Only what
        // happens after it says something about the user.
        if !matches!(act, Act::Type { .. } | Act::Key { .. }) {
            self.put(self.at);
            self.queue.roundtrip(&mut self.state).map_err(wl)?;
            std::thread::sleep(Duration::from_millis(30));
            self.queue.roundtrip(&mut self.state).map_err(wl)?;
            self.state.watch.strain = 0.;
        } else {
            self.state.watch.sent.clear();
        }
        match act {
            Act::Look { .. } | Act::Mark { .. } => Ok(()),
            Act::Move { x, y } => {
                let to = self.place.point((*x, *y))?;
                self.glide(to, stop)
            }
            Act::Click {
                x,
                y,
                button,
                count,
            } => {
                if !(1..=3).contains(count) {
                    return Err("Click one to three times.".into());
                }
                let to = self.place.point((*x, *y))?;
                let code = match button {
                    Button::Left => LEFT,
                    Button::Right => LEFT + 1,
                    Button::Middle => LEFT + 2,
                };
                self.glide(to, stop)?;
                self.wait(Duration::from_millis(40), stop)?;
                for _ in 0..*count {
                    self.press(code, true);
                    let result = self.wait(Duration::from_millis(45), stop);
                    self.press(code, false);
                    result?;
                    self.wait(Duration::from_millis(45), stop)?;
                }
                Ok(())
            }
            Act::Drag { strokes } => {
                let (lines, speed) = plan(&self.place, strokes)?;
                for (i, line) in lines.iter().enumerate() {
                    self.stroke(line, speed, stop).map_err(|e| {
                        format!("{e} {i} of {} strokes were finished.", lines.len())
                    })?;
                }
                Ok(())
            }
            Act::Scroll { x, y, clicks } => {
                if *clicks == 0 || clicks.abs() > 60 {
                    return Err("Scroll 1 to 60 clicks up or down.".into());
                }
                let to = self.place.point((*x, *y))?;
                self.glide(to, stop)?;
                for _ in 0..clicks.abs() {
                    let one = clicks.signum();
                    self.pointer.axis_source(wl_pointer::AxisSource::Wheel);
                    self.pointer.axis_discrete(
                        self.time(),
                        wl_pointer::Axis::VerticalScroll,
                        f64::from(one) * 15.,
                        one,
                    );
                    self.pointer.frame();
                    self.wait(Duration::from_millis(16), stop)?;
                }
                Ok(())
            }
            Act::Type { text } => {
                if text.is_empty() || text.chars().count() > 4000 {
                    return Err("Type 1 to 4000 characters at a time.".into());
                }
                self.write(text, stop)
            }
            Act::Key { keys } => {
                let codes = chord(keys)?;
                self.keymap(&[])?;
                self.chord(&codes, stop)
            }
        }
    }

    /// Whatever went wrong, no button stays down.
    fn release(&mut self) {
        if self.held {
            for code in [LEFT, LEFT + 1, LEFT + 2] {
                self.press(code, false);
            }
        }
        let _ = self.queue.roundtrip(&mut self.state);
    }
}

impl Drop for Hand {
    fn drop(&mut self) {
        self.release();
        self.unmark();
        self.keyboard.destroy();
        self.pointer.destroy();
        let _ = self.queue.roundtrip(&mut self.state);
    }
}

/// True where a line turns by more than about 50 degrees.
fn sharp(a: At, b: At, c: At) -> bool {
    let (ux, uy, vx, vy) = (b.0 - a.0, b.1 - a.1, c.0 - b.0, c.1 - b.1);
    let long = ux.hypot(uy) * vx.hypot(vy);
    long > 0. && (ux * vx + uy * vy) / long < 0.64
}

fn plan(place: &Place, strokes: &[Vec<At>]) -> Result<(Vec<Vec<At>>, f64)> {
    let count: usize = strokes.iter().map(Vec::len).sum();
    if strokes.is_empty()
        || strokes.len() > 400
        || count > 6000
        || strokes.iter().any(Vec::is_empty)
    {
        return Err("Pass 1 to 400 strokes of [x,y] points, 6000 points in all.".into());
    }
    let lines: Vec<Vec<At>> = strokes
        .iter()
        .map(|s| s.iter().map(|&p| place.point(p)).collect())
        .collect::<Result<_>>()?;
    let ink: f64 = lines
        .iter()
        .flat_map(|l| l.windows(2))
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum();
    Ok((lines, (ink / DRAG).max(1100.)))
}

const LEFT: u32 = 0x110;
/// F13 to F24, which no keyboard here has, carry characters that US lacks.
const SPARE: std::ops::Range<u32> = 183..195;
const SPARE_NAME: u32 = 13;
const SHIFT: u32 = 42;

/// Evdev codes for the characters on a US keyboard.
fn typed(c: char) -> Option<Vec<u32>> {
    const ROWS: [(u32, &str, &str); 4] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    match c {
        ' ' => return Some(vec![57]),
        '\n' => return Some(vec![28]),
        '\t' => return Some(vec![15]),
        _ => {}
    }
    ROWS.iter().find_map(|(start, low, high)| {
        let at = |row: &str| row.chars().position(|k| k == c).map(|i| start + i as u32);
        at(low)
            .map(|k| vec![k])
            .or_else(|| at(high).map(|k| vec![SHIFT, k]))
    })
}

/// "ctrl+shift+z" as evdev codes. The compositor's own key is left out, so a
/// shortcut always goes to the window that was looked at.
fn chord(keys: &str) -> Result<Vec<u32>> {
    let mut codes = Vec::new();
    let lower = keys.trim().to_lowercase();
    let mut parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let last = parts.pop().unwrap_or_default();
    for part in parts {
        codes.push(match part {
            "ctrl" | "control" => 29,
            "shift" => SHIFT,
            "alt" => 56,
            _ => return Err("Use ctrl, shift or alt with one key, such as ctrl+l.".into()),
        });
    }
    let code = match last {
        "enter" | "return" => 28,
        "tab" => 15,
        "escape" | "esc" => 1,
        "backspace" => 14,
        "delete" => 111,
        "space" => 57,
        "up" => 103,
        "down" => 108,
        "left" => 105,
        "right" => 106,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        "plus" => 78,
        key => {
            let f = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok());
            match (f, key.chars().next()) {
                (Some(n @ 1..=10), _) => 58 + n,
                (Some(n @ 11..=12), _) => 76 + n,
                (None, Some(c)) if key.chars().count() == 1 => match typed(c).as_deref() {
                    Some([code]) => *code,
                    _ => return Err(format!("There is no key named “{key}”.")),
                },
                _ => return Err(format!("There is no key named “{key}”.")),
            }
        }
    };
    let function = (59..=68).contains(&code) || matches!(code, 87 | 88);
    if function && codes.contains(&29) && codes.contains(&56) {
        return Err("That shortcut switches the whole session.".into());
    }
    codes.push(code);
    Ok(codes)
}

/// Draws the oyster on a connection and a thread of its own, so its animation
/// never holds up the input and goes on between requests.
struct Show {
    pose: Arc<Mutex<Pose>>,
    done: Arc<AtomicBool>,
}

impl Show {
    fn start(output: &str, at: At) -> Result<Self> {
        let pose = Pose {
            at,
            ..Pose::default()
        };
        let show = Self {
            pose: Arc::new(Mutex::new(pose)),
            done: Arc::default(),
        };
        let (pose, done, output) = (show.pose.clone(), show.done.clone(), output.to_string());
        std::thread::Builder::new()
            .name("delulu-oyster".into())
            .spawn(move || {
                if let Err(e) = animate(&output, &pose, &done) {
                    eprintln!("pointer: {e}");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(show)
    }
    fn pose(&self) -> MutexGuard<'_, Pose> {
        self.pose.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

fn animate(output: &str, pose: &Mutex<Pose>, done: &AtomicBool) -> Result<()> {
    const LEAVE: f32 = 0.18;
    const BUFFERS: usize = 3;
    let conn = Connection::connect_to_env().map_err(wl)?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(wl)?;
    let qh = queue.handle();
    let missing = |e| wl(e);
    let shell: Shell = globals.bind(&qh, 1..=4, ()).map_err(missing)?;
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 3..=4, ()).map_err(missing)?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(missing)?;
    let mut state = State::default();
    outputs(&globals, &qh);
    queue.roundtrip(&mut state).map_err(wl)?;
    let screen = state.names.get(output).cloned();
    let screen = screen.ok_or("That screen is no longer connected.")?;
    let side = oyster::SIZE;
    let (surface, layer) = overlay(&compositor, &shell, &screen, (side, side), &qh);
    let read = || *pose.lock().unwrap_or_else(|e| e.into_inner());
    let park = |at: At| {
        let edge = |v: f64| v.round() as i32 - oyster::TIP;
        layer.set_margin(edge(at.1), 0, 0, edge(at.0));
    };
    park(read().at);
    surface.commit();
    queue.roundtrip(&mut state).map_err(wl)?;

    let width = side * 2;
    let bytes = (width * width * 4) as usize;
    let file =
        File::from(memfd_create("delulu-oyster", MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?);
    file.set_len((bytes * BUFFERS) as u64)
        .map_err(|e| e.to_string())?;
    let pool = shm.create_pool(file.as_fd(), (bytes * BUFFERS) as i32, &qh, ());
    let buffers: [_; BUFFERS] = std::array::from_fn(|i| {
        let format = wl_shm::Format::Argb8888;
        pool.create_buffer((i * bytes) as i32, width, width, width * 4, format, &qh, ())
    });
    let mut pix = tiny_skia::Pixmap::new(width as u32, width as u32).ok_or("No picture.")?;
    let mut raw = vec![0; bytes];
    let mut oyster = Oyster::new(read());
    let mut last = Instant::now();
    let mut left = 0.;
    for i in 0.. {
        let now = Instant::now();
        let dt = (now - last).as_secs_f32();
        last = now;
        if done.load(Ordering::Acquire) {
            left += dt / LEAVE;
        }
        if left >= 1. || state.closed {
            break;
        }
        let pose = read();
        oyster.step(pose, dt);
        oyster.draw(&mut pix, left);
        oyster::argb(&pix, &mut raw);
        let slot = i % BUFFERS;
        file.write_all_at(&raw, (slot * bytes) as u64)
            .map_err(|e| e.to_string())?;
        park(pose.at);
        surface.attach(Some(&buffers[slot]), 0, 0);
        surface.damage_buffer(0, 0, width, width);
        surface.commit();
        // This also waits for Niri, so a slow desktop is never flooded.
        queue.roundtrip(&mut state).map_err(wl)?;
        let pace = if oyster.busy() || left > 0. { 14 } else { 33 };
        std::thread::sleep(Duration::from_millis(pace).saturating_sub(now.elapsed()));
    }
    layer.destroy();
    surface.destroy();
    queue.roundtrip(&mut state).map_err(wl)?;
    Ok(())
}

/// The hand between requests. It stays on screen while a job goes on.
#[derive(Default)]
pub struct Desk(Mutex<Session>);
#[derive(Default)]
struct Session {
    hand: Option<Hand>,
    place: Option<Place>,
    used: u64,
}

impl Desk {
    /// Perform one act and return a fresh picture of the window. `stop` ends it
    /// at any moment, releasing what is held.
    pub fn run(&self, act: Act, stop: &dyn Fn() -> bool) -> Result<Value> {
        // Putting the hand away takes a moment. A step in progress takes longer.
        let mut tries = 0;
        let mut s = loop {
            match self.0.try_lock() {
                Ok(s) => break s,
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(_) if tries < 40 => tries += 1,
                Err(_) => return Err("The pointer is still busy with the previous step.".into()),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        s.used += 1;
        if let Act::Look { window } = act {
            if let Some(id) = window {
                crate::navigate::focus(id)?;
            }
            let place = steady(window)?;
            if s.hand
                .as_ref()
                .is_some_and(|h| h.place.output != place.output || h.place.screen != place.screen)
            {
                s.hand = None;
            }
            if let Some(hand) = &mut s.hand {
                hand.place = place.clone();
            } else {
                s.hand = Some(Hand::new(place.clone())?);
            }
            s.place = Some(place);
        } else {
            let old = s.place.clone().ok_or("Look at a window first.")?;
            if locate(Some(old.window))? != old {
                s.place = None;
                return Err("The window moved. Look again before going on.".into());
            }
            if s.hand.is_none() {
                s.hand = Some(Hand::new(old)?);
            }
            let hand = s.hand.as_mut().unwrap();
            hand.checked = Instant::now();
            let result = hand.act(&act, stop);
            hand.release();
            if let Err(e) = result {
                // After a stop or a takeover the screen is the user's again.
                if e.starts_with(STOPPED) || e.starts_with(TAKEN) {
                    s.hand = None;
                    s.place = None;
                }
                return Err(e);
            }
            // Let menus, pages and brushes catch up before the picture.
            for _ in 0..9 {
                std::thread::sleep(Duration::from_millis(50));
                if stop() {
                    s.hand = None;
                    return Err(STOPPED.into());
                }
            }
            // A click may have opened a dialog or another window.
            s.place = Some(steady(None)?);
            let s = &mut *s;
            if let (Some(hand), Some(place)) = (&mut s.hand, &s.place) {
                if hand.place.output == place.output {
                    hand.place = place.clone();
                }
            }
            if s.hand.as_ref().map(|h| &h.place) != s.place.as_ref() {
                s.hand = None;
            }
        }
        let place = s.place.clone().unwrap();
        let peer = niri().map_err(|e| e.to_string())?;
        let (pixels, w, h) = capture::screen(&place.output, peer).map_err(|e| e.to_string())?;
        if stop() {
            s.hand = None;
            return Err(STOPPED.into());
        }
        let size = place.picture();
        let image = png(&crop(&pixels, (w, h), &place), size)?;
        let window = crate::navigate::windows()?
            .into_iter()
            .find(|w| w.id == place.window);
        Ok(json!({"window":window,"width":size.0,"height":size.1,"png":STANDARD.encode(image)}))
    }

    /// A number that changes with every request, for [`Desk::rest`].
    pub fn used(&self) -> u64 {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).used
    }

    /// Put the hand away unless something used it since `used`.
    pub fn rest(&self, used: Option<u64>) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if used.is_none_or(|n| n == s.used) {
            s.hand = None;
            s.place = None;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        s: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            s.names.insert(name, output.clone());
        }
    }
}
impl Dispatch<Cursor, ()> for State {
    fn event(
        s: &mut Self,
        _: &Cursor,
        event: cursor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let cursor::Event::Position { x, y } = event {
            let at = (f64::from(x) / s.zoom, f64::from(y) / s.zoom);
            let before = s.watch.strain;
            s.watch.seen(at);
            if s.cursor.is_some() && (s.watch.sent.is_empty() || s.watch.strain > before) {
                s.moved = Some(Instant::now());
            }
            s.cursor = Some(at);
        }
    }
}
impl Dispatch<Surface, ()> for State {
    fn event(
        s: &mut Self,
        surface: &Surface,
        event: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            layer::Event::Configure { serial, .. } => {
                surface.ack_configure(serial);
            }
            layer::Event::Closed => s.closed = true,
            _ => {}
        }
    }
}
delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore wl_pointer::WlPointer);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore Screens);
delegate_noop!(State: ignore Source);
delegate_noop!(State: ignore Copy);
delegate_noop!(State: ignore Shell);
delegate_noop!(State: ignore Pointers);
delegate_noop!(State: ignore Pointer);
delegate_noop!(State: ignore Keyboards);
delegate_noop!(State: ignore Keyboard);

#[cfg(test)]
mod tests {
    use super::*;

    fn place(rect: [f64; 4]) -> Place {
        Place {
            window: 7,
            output: "DP-2".into(),
            screen: (2560., 1440.),
            rect,
        }
    }

    #[test]
    fn a_point_in_the_picture_is_one_place_on_the_screen() {
        let p = place([12., 46., 1262., 1382.]);
        assert_eq!(p.picture(), (1262, 1382));
        assert_eq!(p.point((100., 200.)).unwrap(), (112., 246.));
        let wide = place([0., 0., 2560., 1440.]);
        assert_eq!(wide.picture(), (1500, 844));
        let at = wide.point((750., 422.)).unwrap();
        assert!((at.0 - 1280.).abs() < 1e-6 && (at.1 - 720.).abs() < 1.);
        assert!(p.point((1262., 5.)).is_err());
        assert!(p.point((f64::NAN, 5.)).is_err());
        // Half of this window hangs off the right edge.
        assert!(place([2000., 0., 1000., 900.]).point((800., 5.)).is_err());
    }

    #[test]
    fn finds_the_window_in_front_and_nothing_else() {
        let windows = json!({"Windows":[
            {"id":1,"is_focused":false,"workspace_id":2,"layout":{}},
            {"id":7,"is_focused":true,"workspace_id":2,"layout":{"window_size":[1262,1382],
             "tile_pos_in_workspace_view":[12.0,46.0],"window_offset_in_tile":[2.0,2.0]}}]});
        let spaces = json!({"Workspaces":[{"id":2,"output":"DP-2"}]});
        let outputs = json!({"Outputs":{"DP-2":{"logical":{"width":2560,"height":1440}}}});
        let found = find(&windows, &spaces, &outputs, Some(7)).unwrap();
        assert_eq!(found, place([14., 48., 1262., 1382.]));
        assert!(find(&windows, &spaces, &outputs, Some(1)).is_err());
    }

    #[test]
    fn crops_and_averages_a_scaled_screen() {
        // A 4 by 2 screen at scale 2. The window is its right half.
        let p = Place {
            screen: (2., 1.),
            rect: [1., 0., 1., 1.],
            ..place([0.; 4])
        };
        let px = |v: u32| v.to_ne_bytes();
        let row = [px(0xff0000), px(0xff0000), px(0x000010), px(0x000030)].concat();
        assert_eq!(crop(&row.repeat(2), (4, 2), &p), [0, 0, 0x20]);
    }

    #[test]
    fn the_users_mouse_wins_but_a_knock_does_not() {
        let mut w = Watch::default();
        for x in 0..20 {
            w.sent((f64::from(x) * 9., 0.));
            w.seen(((f64::from(x) * 9. - 4.).max(0.), 1.));
        }
        assert!(!w.taken() && w.strain == 0.);
        w.seen((171., 12.));
        assert!(!w.taken());
        for y in 1..6 {
            w.seen((171., f64::from(y) * 12.));
        }
        assert!(w.taken());
    }

    #[test]
    fn keys_reach_the_app_and_never_the_session() {
        assert_eq!(chord("Ctrl+Shift+Z").unwrap(), [29, 42, 44]);
        assert_eq!(chord("ctrl+l").unwrap(), [29, 38]);
        assert_eq!(chord("F11").unwrap(), [87]);
        assert_eq!(chord("f5").unwrap(), [63]);
        for bad in ["super+q", "ctrl+alt+f2", "", "ctrl+", "f13", "é"] {
            assert!(chord(bad).is_err(), "{bad}");
        }
        assert_eq!(typed('A').unwrap(), [SHIFT, 30]);
        assert_eq!(typed('~').unwrap(), [SHIFT, 41]);
        assert_eq!(typed('/').unwrap(), [53]);
        assert_eq!(typed('m').unwrap(), [50]);
        assert_eq!(typed('é'), None);
    }

    #[test]
    fn a_drawing_fits_its_time_and_its_window() {
        let p = place([0., 0., 1000., 1000.]);
        let long = vec![vec![(0., 0.), (999., 0.)]; 200];
        let (lines, speed) = plan(&p, &long).unwrap();
        assert_eq!(lines.len(), 200);
        assert!(999. * 200. / speed <= DRAG + 0.01);
        assert_eq!(plan(&p, &[vec![(5., 5.)]]).unwrap().1, 1100.);
        assert!(sharp((0., 0.), (9., 0.), (9., 9.)));
        assert!(!sharp((0., 0.), (9., 0.), (18., 4.)));
        assert!(!sharp((0., 0.), (9., 0.), (9., 0.)));
        assert!(plan(&p, &[]).is_err());
        assert!(plan(&p, &[vec![]]).is_err());
        assert!(plan(&p, &[vec![(0., 0.), (1000., 0.)]]).is_err());
    }
}
