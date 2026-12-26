# Dictation on Niri

Keep the cursor in the destination while recording. The native pearl uses
layer-shell with keyboard interactivity disabled, an empty input region and no
exclusive zone. It stays hidden if it cannot set that region.

Use the [Global Shortcuts portal](https://github.com/niri-wm/niri/wiki/Global-Shortcuts)
when available. Delulu shows the assigned key only after the portal returns a
nonempty trigger. An existing Niri bind to `delulu-talks --toggle` still works.
For a running dictation daemon (`DELULU_DAEMON=1 delulud daemon`), this optional
[Niri binding](https://github.com/niri-wm/niri/wiki/Configuration%3A-Key-Bindings)
forwards down and up separately through `dictation.key`. A 400 ms hold records
until release. A tap starts recording and the next press stops it.

```kdl
binds {
    Mod+Z repeat=false {
        press { spawn "delulud" "press"; }
        release { spawn "delulud" "release"; }
    }
}
```

Choose one binding for the key. Delulu does not edit the compositor configuration
or claim that a manual binding is registered with the portal.

## Paste boundary

On Niri, the configured paste shortcut uses a virtual keyboard on the user's
seat. The app and daemon remember the focused window ID, PID, focus timestamp
and compositor identity at recording start. Reinsert takes a new target. Before
sending one chord, Delulu requires a matching Wayland and Niri IPC peer, one
keyboard seat, the virtual keyboard protocol, a closed overview and matching
focus. Missing or changed evidence leaves the text on the clipboard. The log
uses `delivery=clipboard` to avoid triggering old journal-based paste bridges.
Turning off insertion or using `DELULU_NO_PORTALS=1` also keeps delivery copy-only.

The final focus check and the chord are separate operations. Niri cannot
guarantee the same text field or detect every popup this way. A successful
shortcut means the compositor processed the requests. Only the receiving
application can confirm the text. This path is restricted to intentional
dictation and history reinsertion. It offers no isolated agent input.

## Verification

Boran ran Wayland on stock Niri 26.04 (v26.04-392-ge94de141). Read-only checks
found GlobalShortcuts v2, layer-shell v5 and virtual keyboard v1, with no
RemoteDesktop backend. The live configuration and desktop were left untouched.

The isolated test uses Xvfb, a private D-Bus session, a temporary home and
runtime directory, Niri, wtype and Python with GTK 3 bindings. Run from the
repository root with the default Cargo target directory.

```sh
cargo build -p delulu-daemon -p delulu-pill
cargo build -p delulu-desktop --example paste
python3 crates/desktop/tests/niri.py
cargo test -p delulu-desktop -p delulu-daemon -p delulu-dictation -p delulu-pill -p delulu-proto
```

Verified a real nested Niri binding through the CLI to a test Unix socket,
the native pearl over a focused GTK entry, and exact Unicode delivery with
Shift+Insert, Ctrl+V and Ctrl+Shift+V (the entry handles the terminal shortcut).
Switching windows before delivery left both entries empty. Separate daemon
integration tests use fake audio to exercise the other end of the socket.
Live portal approval, physical key events and real-desktop separation remain
unverified.
