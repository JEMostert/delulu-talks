# Dictation on Niri

Keep the cursor in the destination while recording. The native pearl uses
layer-shell with keyboard interactivity disabled, an empty input region and no
exclusive zone. It stays hidden if it cannot set that region.

Talks recognizes a single direct `delulu-talks --toggle` binding in the main
Niri KDL file. A spawn on both press and release is hold-to-talk. A single
spawn is a toggle. The app reads the configured binding and checks it with
`niri validate`. Niri IPC does not report active keybindings. The standalone
app skips portal registration for this shortcut.

Use the pencil beside **Hotkey** and choose **Save shortcut** to change the
existing direct binding. Delulu checks for common aliases and conflicts,
validates a temporary copy and atomically replaces just the key name in
the configuration. Linked and read-only files remain untouched. Shell
wrappers, include files and ambiguous bindings require manual configuration.
Other setups continue to use the [Global Shortcuts portal](https://github.com/niri-wm/niri/wiki/Global-Shortcuts).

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

Choose one binding for the key. The daemon example uses its own gesture
handling and is outside the direct shortcut editor.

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
RemoteDesktop backend. The current app detected the existing Super+Z press and release binding.
The obsolete journal-based paste helper was stopped, backed up and removed
from startup. The binding itself was unchanged. A private native session
verified shortcut editing, settings round trips and loading Parakeet, then
Whisper and then Parakeet again. The UI checks used simulated IPC in both
themes, including rapid consecutive edits.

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
