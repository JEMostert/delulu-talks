//! One isolated Wayland connection per picture. Previews bind only the toplevel
//! capture protocol. [`screen`] serves the pointer, which needs exact positions.

use std::{
    collections::HashMap,
    env,
    fs::File,
    io,
    os::{fd::AsFd, unix::fs::FileExt},
    path::PathBuf,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::{
    fs::{memfd_create, MemfdFlags},
    net::{sockopt::socket_peercred, UCred},
};
use wayland_client::{
    delegate_noop, event_created_child,
    protocol::{wl_buffer, wl_callback, wl_output, wl_registry, wl_shm, wl_shm_pool},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1 as Handle},
        ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1 as List},
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1 as Sources,
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as Screens,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{
            self as frame, ExtImageCopyCaptureFrameV1 as CaptureFrame,
        },
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1 as Manager, Options},
        ext_image_copy_capture_session_v1::{
            self as session, ExtImageCopyCaptureSessionV1 as Session,
        },
    },
};

use crate::{
    niri::{connect, readable},
    Frame, Window,
};

const UNAVAILABLE: &str = "Wayland toplevel capture is unavailable.";
const CHANGED: &str = "The selected window changed. Select it again.";

pub(super) fn supported(peer: UCred) -> bool {
    Client::new(peer, Duration::from_millis(200)).is_ok()
}

pub(super) fn read(window: &Window, peer: UCred, current: &dyn Fn() -> bool) -> io::Result<Frame> {
    let mut client = Client::new(peer, Duration::from_secs(3))?;
    let qh = client.queue.handle();
    let _list = client.bind::<List>();
    let sources = client.bind::<Sources>();
    client.sync()?;
    let handle = client.state.target(window)?.clone();
    let source = sources.create_source(&handle, &qh, ());
    let (pixels, width, height) = client.grab(&source, |s| {
        current() && !s.flipped && s.target(window).ok() == Some(&handle)
    })?;
    encode(&pixels, width, height, window.token.clone())
}

/// Everything on one screen, as native-endian XRGB in physical pixels.
pub(super) fn screen(name: &str, peer: UCred) -> io::Result<(Vec<u8>, u32, u32)> {
    let mut client = Client::new(peer, Duration::from_secs(3))?;
    let qh = client.queue.handle();
    let screens: Screens = client.bind();
    for id in client.state.outputs.clone() {
        client
            .registry
            .bind::<wl_output::WlOutput, _, _>(id, 4, &qh, ());
    }
    client.sync()?;
    let output = client.state.names.get(name).cloned();
    let output = output.ok_or_else(|| io::Error::other("That screen is no longer connected."))?;
    let source = screens.create_source(&output, &qh, ());
    let (mut pixels, width, height) = client.grab(&source, |_| true)?;
    // Niri inside another window system draws its screen upside down.
    if client.state.flipped {
        let row = width as usize * 4;
        pixels = pixels.rchunks_exact(row).flatten().copied().collect();
    }
    Ok((pixels, width, height))
}

impl Client {
    fn grab(
        &mut self,
        source: &Source,
        current: impl Fn(&State) -> bool,
    ) -> io::Result<(Vec<u8>, u32, u32)> {
        let client = self;
        let qh = client.queue.handle();
        let manager = client.bind::<Manager>();
        let shm = client.bind::<wl_shm::WlShm>();
        let session = manager.create_session(source, Options::empty(), &qh, ());
        client.wait(|s| s.constraints)?;
        if !client.state.xrgb {
            return Err(io::Error::other(
                "The compositor does not support XRGB window previews.",
            ));
        }
        if !current(&client.state) {
            return Err(io::Error::other(CHANGED));
        }
        let (width, height) = client.state.size;
        let size = checked_size(width, height)?;
        let file = File::from(memfd_create("delulu-preview", MemfdFlags::CLOEXEC)?);
        file.set_len(size as u64)?;
        let pool = shm.create_pool(file.as_fd(), size as i32, &qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            (width * 4) as i32,
            wl_shm::Format::Xrgb8888,
            &qh,
            (),
        );
        let frame = session.create_frame(&qh, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        client.wait(|s| s.ready)?;
        if !current(&client.state) || !(client.state.normal || client.state.flipped) {
            return Err(io::Error::other(CHANGED));
        }
        let mut pixels = vec![0; size];
        file.read_exact_at(&mut pixels, 0)?;
        Ok((pixels, width, height))
    }
}

fn checked_size(width: u32, height: u32) -> io::Result<usize> {
    width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n > 0 && n <= 96 * 1024 * 1024)
        .map(|n| n as usize)
        .ok_or_else(|| io::Error::other("Window is empty or too large to preview."))
}

// Bound even incompressible previews below the daemon's 4 MiB JSON line limit.
fn encode(pixels: &[u8], width: u32, height: u32, token: String) -> io::Result<Frame> {
    let scale = width.max(height).max(900) as u64;
    let w = (u64::from(width) * 900 / scale).max(1);
    let h = (u64::from(height) * 900 / scale).max(1);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let row = y * u64::from(height) / h * u64::from(width);
        for x in 0..w {
            let at = (row + x * u64::from(width) / w) as usize * 4;
            let p = u32::from_ne_bytes(pixels[at..at + 4].try_into().unwrap());
            rgb.extend_from_slice(&p.to_be_bytes()[1..]);
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&rgb)?;
    Ok(Frame {
        token,
        width: w as u32,
        height: h as u32,
        png: STANDARD.encode(png),
    })
}

struct Client {
    conn: Connection,
    registry: wl_registry::WlRegistry,
    queue: EventQueue<State>,
    state: State,
    deadline: Instant,
}

impl Client {
    fn new(peer: UCred, timeout: Duration) -> io::Result<Self> {
        let display =
            env::var_os("WAYLAND_DISPLAY").ok_or_else(|| io::Error::other(UNAVAILABLE))?;
        let path = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").unwrap_or_default()).join(display);
        if !path.is_absolute() {
            return Err(io::Error::other(UNAVAILABLE));
        }
        let socket = connect(&path)?;
        if socket_peercred(&socket)? != peer {
            return Err(io::Error::other(
                "Wayland and Niri belong to different processes.",
            ));
        }
        let conn = Connection::from_socket(socket).map_err(io::Error::other)?;
        let queue = conn.new_event_queue();
        let registry = conn.display().get_registry(&queue.handle(), ());
        let mut client = Self {
            conn,
            registry,
            queue,
            state: State::default(),
            deadline: Instant::now() + timeout,
        };
        client.sync()?;
        for interface in [
            List::interface(),
            Sources::interface(),
            Manager::interface(),
            wl_shm::WlShm::interface(),
        ] {
            if !client.state.globals.contains_key(interface.name) {
                return Err(io::Error::other(UNAVAILABLE));
            }
        }
        Ok(client)
    }

    fn bind<T: Proxy + 'static>(&self) -> T
    where
        State: Dispatch<T, ()>,
    {
        self.registry.bind(
            self.state.globals[T::interface().name],
            1,
            &self.queue.handle(),
            (),
        )
    }

    fn sync(&mut self) -> io::Result<()> {
        self.state.synced = false;
        self.conn.display().sync(&self.queue.handle(), ());
        self.wait(|s| s.synced)
    }

    fn wait(&mut self, done: impl Fn(&State) -> bool) -> io::Result<()> {
        loop {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(io::Error::other)?;
            if self.state.failed {
                return Err(io::Error::other("Wayland stopped or refused capture."));
            }
            if done(&self.state) {
                return Ok(());
            }
            self.queue.flush().map_err(io::Error::other)?;
            if let Some(guard) = self.queue.prepare_read() {
                let left = self.deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || !readable(&self.conn, left)? {
                    return Err(io::Error::other("Wayland preview timed out."));
                }
                guard.read().map_err(io::Error::other)?;
            }
        }
    }
}

#[derive(Default)]
struct Identity {
    id: String,
    title: Option<String>,
    app_id: Option<String>,
    complete: bool,
}

#[derive(Default)]
struct State {
    globals: HashMap<String, u32>,
    outputs: Vec<u32>,
    names: HashMap<String, wl_output::WlOutput>,
    handles: HashMap<Handle, Identity>,
    size: (u32, u32),
    xrgb: bool,
    synced: bool,
    constraints: bool,
    normal: bool,
    flipped: bool,
    ready: bool,
    failed: bool,
}

impl State {
    fn target(&self, window: &Window) -> io::Result<&Handle> {
        let mut matching = self.handles.iter().filter(|(_, meta)| meta.id == window.id);
        let (handle, meta) = matching.next().ok_or_else(|| io::Error::other(CHANGED))?;
        if matching.next().is_some()
            || !meta.complete
            || meta.app_id != window.app_id
            || meta.title != window.title
        {
            return Err(io::Error::other(CHANGED));
        }
        Ok(handle)
    }
}

delegate_noop!(State: ignore Sources);
delegate_noop!(State: ignore Screens);
delegate_noop!(State: ignore Source);
delegate_noop!(State: ignore Manager);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if version >= 1 => {
                if interface == "wl_output" && version >= 4 {
                    s.outputs.push(name);
                }
                s.globals.insert(interface, name);
            }
            wl_registry::Event::GlobalRemove { name } => s.globals.retain(|_, id| *id != name),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.synced = true;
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

impl Dispatch<List, ()> for State {
    event_created_child!(State, List, [list::EVT_TOPLEVEL_OPCODE => (Handle, ())]);
    fn event(
        s: &mut Self,
        _: &List,
        event: list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            list::Event::Toplevel { toplevel } => {
                s.handles.insert(toplevel, Identity::default());
            }
            list::Event::Finished => s.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<Handle, ()> for State {
    fn event(
        s: &mut Self,
        handle: &Handle,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(meta) = s.handles.get_mut(handle) else {
            return;
        };
        meta.complete = false;
        match event {
            handle::Event::Identifier { identifier } => meta.id = identifier,
            handle::Event::Title { title } => meta.title = Some(title),
            handle::Event::AppId { app_id } => meta.app_id = Some(app_id),
            handle::Event::Done => meta.complete = true,
            handle::Event::Closed => {
                s.handles.remove(handle);
            }
            _ => {}
        }
    }
}

impl Dispatch<Session, ()> for State {
    fn event(
        s: &mut Self,
        _: &Session,
        event: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            session::Event::BufferSize { width, height } if !s.constraints => {
                s.size = (width, height)
            }
            session::Event::ShmFormat {
                format: WEnum::Value(wl_shm::Format::Xrgb8888),
            } => s.xrgb = true,
            session::Event::Done if !s.constraints => s.constraints = true,
            session::Event::Stopped | session::Event::BufferSize { .. } | session::Event::Done => {
                s.failed = true
            }
            _ => {}
        }
    }
}

impl Dispatch<CaptureFrame, ()> for State {
    fn event(
        s: &mut Self,
        _: &CaptureFrame,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Transform { transform } => {
                s.normal = transform == WEnum::Value(wl_output::Transform::Normal);
                s.flipped = transform == WEnum::Value(wl_output::Transform::Flipped180);
            }
            frame::Event::Ready => s.ready = true,
            frame::Event::Failed { .. } => s.failed = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_overflow_and_excessive_buffers() {
        assert!(checked_size(u32::MAX, u32::MAX).is_err());
        assert!(checked_size(0, 100).is_err());
        assert!(checked_size(9000, 5000).is_err());
        assert_eq!(checked_size(3840, 2160).unwrap(), 33_177_600);
    }

    #[test]
    fn xrgb_to_png_preserves_color_and_bounds_size() {
        let pixels = 0xff1a2b3cu32.to_ne_bytes().repeat(1800);
        let frame = encode(&pixels, 1800, 1, "id".into()).unwrap();
        assert_eq!((frame.width, frame.height), (900, 1));
        let bytes = STANDARD.decode(frame.png).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut decoded).unwrap();
        assert_eq!(decoded, [0x1a, 0x2b, 0x3c].repeat(900));
    }
}
