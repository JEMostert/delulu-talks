use super::*;

fn inventory() -> Snapshot {
    let mut view = Snapshot::offline("", 1);
    view.connected = true;
    view.windows.push(Window {
        id: "10".into(),
        token: "fixture".into(),
        title: None,
        app_id: None,
        pid: Some(12),
        workspace_id: None,
        focused: false,
        width: 200,
        height: 100,
        protocol: Protocol::Wayland,
    });
    view
}

fn drag() -> Gesture {
    Gesture::Drag {
        from: Point { x: 1.25, y: 3. },
        to: Point { x: 150.5, y: 50.25 },
        duration_ms: 32,
    }
}

#[test]
fn no_stock_gesture_can_reach_an_input_route() {
    let mut view = inventory();
    for json in [
        r#"{"kind":"click","at":{"x":0.1,"y":0}}"#,
        r#"{"kind":"drag","from":{"x":0,"y":0},"to":{"x":10,"y":10},"duration_ms":50}"#,
        r#"{"kind":"scroll","at":{"x":0,"y":0},"dx":0,"dy":12}"#,
        r#"{"kind":"key","key":"enter"}"#,
        r#"{"kind":"text","text":"café"}"#,
    ] {
        let gesture = serde_json::from_str(json).unwrap();
        assert_eq!(request(&view, "fixture", gesture).unwrap_err(), NO_INPUT);
    }
    assert!(
        serde_json::from_str::<Gesture>(r#"{"kind":"key","key":"enter","trusted":true}"#).is_err()
    );
    assert!(request(&view, "expired", drag()).is_err());
    view.windows[0].protocol = Protocol::Xwayland;
    assert!(request(&view, "fixture", drag())
        .unwrap_err()
        .contains("native"));
    view.windows[0].protocol = Protocol::Unknown;
    assert!(request(&view, "fixture", drag())
        .unwrap_err()
        .contains("native"));
    view.windows[0].protocol = Protocol::Wayland;
    let mut sibling = view.windows[0].clone();
    sibling.token = "sibling".into();
    sibling.focused = true;
    view.windows.push(sibling);
    assert!(request(&view, "fixture", drag())
        .unwrap_err()
        .contains("human focus"));
}

#[test]
fn reject_invalid_paths_before_claiming_anything() {
    let view = inventory();
    let w = &view.windows[0];
    for x in [-0.1, 200., f64::INFINITY, f64::NAN] {
        assert!(Gesture::Click {
            at: Point { x, y: 0. }
        }
        .plan(w)
        .is_err());
    }
    assert!(Gesture::Text {
        text: "hidden\nsubmit".into()
    }
    .plan(w)
    .is_err());
    assert!(Gesture::Drag {
        from: Point { x: 0., y: 0. },
        to: Point { x: 0.001, y: 0. },
        duration_ms: 50
    }
    .plan(w)
    .is_err());
}

// The compositor owns a client and its surface for the duration of a gesture.
// This reference lease lives exclusively on a socket pair in the test process.
struct FixtureSeat {
    pointer: server::WlPointer,
    surface: server::WlSurface,
    claimed: bool,
    down: bool,
    revoke_at_ms: Option<u32>,
}

impl FixtureSeat {
    fn button(&mut self, time: u32, down: bool) {
        use wayland_server::protocol::wl_pointer::ButtonState;
        let button = if down {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        };
        self.pointer.button(2, time, 0x110, button);
        self.down = down;
    }
}

impl ExclusiveSeat for FixtureSeat {
    fn claim(&mut self, target: &Window) -> Result<(), String> {
        if self.claimed || target.token != "fixture" {
            return Err("Busy or stale surface".into());
        }
        self.claimed = true;
        self.pointer.enter(1, &self.surface, 0., 0.);
        Ok(())
    }

    fn deliver_if_owned(&mut self, time: u32, action: &Action) -> Result<(), String> {
        if !self.claimed || self.revoke_at_ms.is_some_and(|t| time >= t) {
            return Err("Compositor revoked the lease".into());
        }
        match action {
            Action::Motion(p) => self.pointer.motion(time, p.x, p.y),
            Action::Button(down) => self.button(time, *down),
            _ => return Err("Pointer fixture only".into()),
        }
        Ok(())
    }

    fn release(&mut self) {
        if self.down {
            self.button(self.revoke_at_ms.unwrap_or(0), false);
        }
        self.pointer.leave(3, &self.surface);
        self.claimed = false;
    }
}

#[test]
fn private_wayland_stream_gets_fractional_drag_and_releases_on_takeover() {
    let view = inventory();
    let (mut client, mut seat) = server::fixture();
    dispatch(&view, "fixture", drag(), Some(&mut seat)).unwrap();
    let stream = client.receive();
    assert_eq!(stream.moves.first(), Some(&(0, 1.25, 3.)));
    assert_eq!(stream.moves.last(), Some(&(32, 150.5, 50.25)));
    assert_eq!(stream.moves.len(), 5);
    assert_eq!(stream.buttons, [(0, true), (32, false)]);
    assert!(!seat.claimed && !seat.down);

    seat.revoke_at_ms = Some(12);
    assert!(dispatch(&view, "fixture", drag(), Some(&mut seat)).is_err());
    let stream = client.receive();
    assert_eq!(stream.moves.len(), 2);
    assert_eq!(stream.buttons, [(0, true), (12, false)]);
    assert!(!seat.claimed && !seat.down);

    seat.claimed = true;
    assert!(dispatch(&view, "fixture", drag(), Some(&mut seat)).is_err());
    assert!(
        seat.claimed,
        "an unsuccessful claim must not release another owner"
    );
}

// No display socket path is opened. Both endpoints are private UnixStream
// pairs and neither endpoint reads WAYLAND_DISPLAY.
mod server {
    use std::{os::unix::net::UnixStream, sync::Arc, time::Duration};

    use wayland_client::{
        delegate_noop,
        protocol::{wl_compositor, wl_pointer, wl_registry, wl_seat, wl_surface},
        Connection, Dispatch, EventQueue, QueueHandle, WEnum,
    };
    pub(super) use wayland_server::protocol::{wl_pointer::WlPointer, wl_surface::WlSurface};
    use wayland_server::{
        protocol::{wl_compositor::WlCompositor, wl_seat::WlSeat},
        Client, DataInit, Display, DisplayHandle, GlobalDispatch, New,
    };

    use super::FixtureSeat;

    #[derive(Default)]
    struct Resources {
        pointer: Option<WlPointer>,
        surface: Option<WlSurface>,
    }

    impl GlobalDispatch<WlCompositor, ()> for Resources {
        fn bind(
            _: &mut Self,
            _: &DisplayHandle,
            _: &Client,
            object: New<WlCompositor>,
            _: &(),
            init: &mut DataInit<'_, Self>,
        ) {
            init.init(object, ());
        }
    }

    impl GlobalDispatch<WlSeat, ()> for Resources {
        fn bind(
            _: &mut Self,
            _: &DisplayHandle,
            _: &Client,
            object: New<WlSeat>,
            _: &(),
            init: &mut DataInit<'_, Self>,
        ) {
            let seat = init.init(object, ());
            seat.capabilities(wayland_server::protocol::wl_seat::Capability::Pointer);
        }
    }

    macro_rules! requests {
        ($resource:ty, $request:ty, $s:ident, $r:ident, $init:ident, $body:block) => {
            impl wayland_server::Dispatch<$resource, ()> for Resources {
                fn request($s: &mut Self, _: &Client, _: &$resource, $r: $request, _: &(), _: &DisplayHandle, $init: &mut DataInit<'_, Self>) $body
            }
        };
    }

    requests!(
        WlCompositor,
        wayland_server::protocol::wl_compositor::Request,
        state,
        request,
        init,
        {
            if let wayland_server::protocol::wl_compositor::Request::CreateSurface { id } = request
            {
                state.surface = Some(init.init(id, ()));
            }
        }
    );
    requests!(
        WlSeat,
        wayland_server::protocol::wl_seat::Request,
        state,
        request,
        init,
        {
            if let wayland_server::protocol::wl_seat::Request::GetPointer { id } = request {
                state.pointer = Some(init.init(id, ()));
            }
        }
    );
    requests!(
        WlPointer,
        wayland_server::protocol::wl_pointer::Request,
        _state,
        _request,
        _init,
        {}
    );
    requests!(
        WlSurface,
        wayland_server::protocol::wl_surface::Request,
        _state,
        _request,
        _init,
        {}
    );

    #[derive(Default)]
    pub(super) struct Stream {
        pub(super) moves: Vec<(u32, f64, f64)>,
        pub(super) buttons: Vec<(u32, bool)>,
    }
    delegate_noop!(Stream: ignore wl_compositor::WlCompositor);
    delegate_noop!(Stream: ignore wl_surface::WlSurface);

    impl Dispatch<wl_registry::WlRegistry, ()> for Stream {
        fn event(
            _: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name, interface, ..
            } = event
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        registry
                            .bind::<wl_compositor::WlCompositor, _, _>(name, 1, qh, ())
                            .create_surface(qh, ());
                    }
                    "wl_seat" => {
                        registry.bind::<wl_seat::WlSeat, _, _>(name, 1, qh, ());
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for Stream {
        fn event(
            _: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities { .. } = event {
                seat.get_pointer(qh, ());
            }
        }
    }

    impl Dispatch<wl_pointer::WlPointer, ()> for Stream {
        fn event(
            s: &mut Self,
            _: &wl_pointer::WlPointer,
            event: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_pointer::Event::Motion {
                    time,
                    surface_x,
                    surface_y,
                } => s.moves.push((time, surface_x, surface_y)),
                wl_pointer::Event::Button { time, state, .. } => s.buttons.push((
                    time,
                    state == WEnum::Value(wl_pointer::ButtonState::Pressed),
                )),
                _ => {}
            }
        }
    }

    pub(super) struct Fixture {
        conn: Connection,
        queue: EventQueue<Stream>,
        display: Display<Resources>,
    }

    impl Fixture {
        pub(super) fn receive(&mut self) -> Stream {
            self.display.flush_clients().unwrap();
            assert!(crate::niri::readable(&self.conn, Duration::from_secs(1)).unwrap());
            let mut stream = Stream::default();
            self.queue.blocking_dispatch(&mut stream).unwrap();
            stream
        }
    }

    pub(super) fn fixture() -> (Fixture, FixtureSeat) {
        let display = Display::<Resources>::new().unwrap();
        let mut handle = display.handle();
        handle.create_global::<Resources, WlCompositor, _>(1, ());
        handle.create_global::<Resources, WlSeat, _>(1, ());
        let (server, client) = UnixStream::pair().unwrap();
        handle.insert_client(server, Arc::new(())).unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut fixture = Fixture {
            conn,
            queue,
            display,
        };
        let mut resources = Resources::default();
        for n in 0..3 {
            fixture.queue.flush().unwrap();
            fixture.display.dispatch_clients(&mut resources).unwrap();
            if n < 2 {
                fixture.receive();
            }
        }
        let seat = FixtureSeat {
            pointer: resources.pointer.unwrap(),
            surface: resources.surface.unwrap(),
            claimed: false,
            down: false,
            revoke_at_ms: None,
        };
        (fixture, seat)
    }
}
