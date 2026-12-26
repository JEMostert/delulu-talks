//! A single fixed paste chord for dictation. Never exposed as an agent tool.
//! A separate keymap avoids interpreting a physical V as a different letter.

use crate::capabilities::{Focus, Ipc};
use crate::insert_types::PasteKey;
use rustix::{
    fs::{memfd_create, MemfdFlags},
    net::sockopt::socket_peercred,
};
use std::{
    io::Write,
    os::fd::AsFd,
    time::{Duration, Instant},
};
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_keyboard, wl_registry, wl_seat},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
};

const KEYMAP: &str = concat!(
    r#"xkb_keymap {
        xkb_keycodes { include "evdev+aliases(qwerty)" };
        xkb_types { include "complete" };
        xkb_compatibility { include "complete" };
        xkb_symbols { include "pc+us" };
    };"#,
    "\0"
);

// Linux evdev, independent of the actual keyboard. Send real modifier key
// transitions, never an absolute modifiers mask that can clear the user's keys.
fn chord(paste: PasteKey) -> &'static [u32] {
    const CTRL: u32 = 29;
    const SHIFT: u32 = 42;
    const V: u32 = 47;
    const INSERT: u32 = 110;
    match paste {
        PasteKey::ShiftInsert => &[SHIFT, INSERT],
        PasteKey::CtrlV => &[CTRL, V],
        PasteKey::CtrlShiftV => &[CTRL, SHIFT, V],
    }
}

#[derive(Default)]
struct State {
    keyboard: bool,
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
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        this: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            this.keyboard = capabilities
                .into_result()
                .is_ok_and(|caps| caps.contains(wl_seat::Capability::Keyboard));
        }
    }
}
delegate_noop!(State: ignore Manager);
delegate_noop!(State: ignore Keyboard);

/// None performs a read-only probe. Use a single bounded interval, including
/// the last focus check. A worker stalled in a compositor roundtrip can never
/// wake up and send keys long after the caller has fallen back to copy.
pub(crate) async fn run(paste: Option<(Focus, PasteKey)>) -> Result<(), String> {
    let budget = Duration::from_millis(500);
    let deadline = Instant::now() + budget;
    tokio::time::timeout(
        budget,
        tokio::task::spawn_blocking(move || perform(paste, deadline)),
    )
    .await
    .map_err(|_| "Niri paste timed out")?
    .map_err(|e| e.to_string())?
}

fn perform(paste: Option<(Focus, PasteKey)>, deadline: Instant) -> Result<(), String> {
    let mut ipc = Ipc::connect()?;
    ipc.probe()?;
    let conn = Connection::connect_to_env().map_err(|e| format!("Wayland connection: {e}"))?;
    if socket_peercred(&conn).map_err(|e| e.to_string())? != ipc.peer {
        return Err("Niri and Wayland belong to different sessions".into());
    }
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
    let seats = globals
        .contents()
        .with_list(|list| list.iter().filter(|g| g.interface == "wl_seat").count());
    if seats != 1 {
        return Err("Need exactly one Wayland seat for dictation".into());
    }
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let manager: Manager = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "Niri does not offer a virtual keyboard")?;
    let mut state = State::default();
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    if !state.keyboard {
        return Err("The Wayland seat has no keyboard".into());
    }
    let Some((target, paste)) = paste else {
        return Ok(());
    };
    let fd = memfd_create("delulu-dictation", MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::from(fd);
    file.write_all(KEYMAP.as_bytes())
        .map_err(|e| e.to_string())?;
    let vk = manager.create_virtual_keyboard(&seat, &qh, ());
    vk.keymap(
        wl_keyboard::KeymapFormat::XkbV1 as u32,
        file.as_fd(),
        KEYMAP.len() as u32,
    );
    queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    ipc.verify(&target)?;
    if !state.keyboard || Instant::now() >= deadline {
        return Err("Niri keyboard or focus check expired".into());
    }
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let time = (now.tv_sec * 1000 + now.tv_nsec / 1_000_000) as u32;
    // One batch, no delay with keys down, and no retry on ambiguous delivery.
    for &code in chord(paste) {
        vk.key(time, code, wl_keyboard::KeyState::Pressed as u32);
    }
    for &code in chord(paste).iter().rev() {
        vk.key(time, code, wl_keyboard::KeyState::Released as u32);
    }
    vk.destroy();
    queue
        .roundtrip(&mut state)
        .map_err(|e| format!("Niri did not acknowledge the paste shortcut: {e}"))?;
    Ok(())
}
