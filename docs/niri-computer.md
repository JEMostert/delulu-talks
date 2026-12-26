# Computer on Niri

Open **Settings → Advanced tools → Computer** for a live list of windows. Select one and choose **Capture once** for a local preview. The selection alone captures no pixels. If an editor cannot take independent input, save the draft from Tasks. Dictation has its [own intentional insertion path](niri-dictation.md).

## Requested navigation

Dive sends the model a code-first instruction with every request. It applies to each step across all apps. The model chooses how to act, and the CLI remains available for manual use.

Dive can switch to a window or open a T3 thread through the installed `delulud` CLI. `delulud desktop windows` lists titles and IDs. `desktop focus ID` and `desktop go NAME` change the foreground window and check Niri's focus. If needed, `go` requests an installed application through its desktop entry. `desktop apps NAME` lists matches. `desktop open TARGET` requests a website, existing file or folder through its desktop handler.

`delulud desktop thread LINK` converts a T3 thread link to the registered desktop deep link. Dive's model uses T3's search and send tools for finding a thread and sending explicitly requested messages. The CLI reports the focused T3 window. A matching title helps verify the result but cannot prove the selected thread ID. These commands involve no synthetic click, pointer motion or typing. These foreground operations may change your focus. The separate `--navigate` MCP grant allows the same actions, including access to window titles.

## Local API and privacy

- `delulud tasks '{"op":"computer"}'` opens a subscription or reads its latest state. The daemon requests `Version` and `EventStream` over one Niri socket owned by the current user. It tracks window additions, changes, closes, focus and layout changes. The first snapshot may still be connecting. Re-read while observing. No poll for 15 seconds expires the subscription.
- `{"op":"capture","token":"…"}` is a separate, explicit request to the same daemon. Use the opaque token from the selected entry. The result contains a base64 PNG up to 900 pixels on its longest edge. Treat titles, tokens and images as sensitive. The crate keeps no image history or files. Local callers must manage any copies they make.
- Stop-all, stream failure, replacement, resize and loss of application focus to a non-window surface invalidate selections. A capture requires an application to have focus, though the selected window can be in the background. The daemon also stops observation on a reported session lock.
- The capture connection must have the same kernel peer credentials as Niri IPC. Delulu pairs the decimal [Niri mapped ID](https://github.com/niri-wm/niri/blob/e94de141/src/window/mapped.rs) with exactly one [foreign toplevel](https://github.com/niri-wm/niri/blob/e94de141/src/protocols/foreign_toplevel.rs) and checks title and app ID. It requests one frame through [image-copy-capture](https://github.com/niri-wm/niri/blob/e94de141/src/handlers/image_copy_capture.rs) using an anonymous memory buffer. Missing globals, ambiguous identity, unsupported format, timeout or target loss abort the request. There is no full-display fallback. Niri's screenshot action also writes the clipboard, so Delulu never calls it.

## The pointer

`delulud pointer` drives a visible pointer and keyboard in the window in front. The running app performs each step, so Stop all reaches it.

```sh
delulud pointer look 7                 # switch to window 7 and picture it
delulud pointer click 445 25           # also: right, middle, and a count
delulud pointer drag '[[[120,150],[720,150],[420,650],[120,150]],[[420,310]]]'
delulud pointer scroll 300 300 3
printf %s 'Example' | delulud pointer type @stdin
delulud pointer key ctrl+z
delulud pointer mark '[{"ring":[1190,85,34,34],"text":"Download"}]' 12
```

- Each command prints the window, the size of its picture and a private PNG under `$XDG_RUNTIME_DIR/delulu-talks/pointer`. The newest six are kept. Points are pixels in that picture. A window longer than 1500 pixels is scaled down, and points are scaled back.
- Input uses Niri's `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1`, so apps get ordinary trusted events. There is one seat: the pointer is the user's own cursor. An `ext_image_copy_capture` cursor session reports where the cursor really is. A difference from where Delulu put it means that the user took the mouse, and the held button is released.
- Focus, window position and the overview are checked every 150 ms while something is held. A moved window needs a new look. A drag takes at most about 50 seconds. The compositor's own key and Ctrl+Alt+F-keys are refused.
- The oyster and the marks are layer-shell surfaces with an empty input region and no keyboard interactivity. The oyster runs on its own thread and leaves 45 seconds after the last step.
- Rotated screens are not supported. The MCP server does not offer these commands.

## Input boundary

Boran reported Niri 26.04 (`v26.04-392-ge94de141`) on Wayland with xwayland-satellite. Neither [stock IPC](https://github.com/niri-wm/niri/blob/e94de141/niri-ipc/src/lib.rs) nor the [experimental AgentInput patch](https://github.com/lihaoze123/niri-computer-use/blob/main/docs/agent-input.md) provides the required takeover guarantee. The patch can mix input across windows sharing one Wayland client and suppress physical pointer delivery. Its AgentScreenshot writes files and can affect window rules. [Discussion 4547](https://github.com/niri-wm/niri/discussions/4547) describes logical seats and their limits. No compositor patch is installed or bundled.

**Background gestures, without the shared cursor, remain blocked**, including on patched Niri. The request parser and planner cover click, drag, scroll, a small key allowlist and single-line text. Points use logical window coordinates with 1/256-pixel precision. Preview pixels include scaling and possibly shadows, so the planner never assumes a preview-to-content mapping. A known XWayland bridge executable is labeled XWayland. Other identified Wayland peers are labeled Wayland, unresolved peers unknown. These process hints cannot prove client identity.

Enabling one GUI worker requires compositor-side ownership of the exact surface generation and whole client. Physical input on any sibling, popup or grab changes, activation, lock, timeout, target loss, stop or disconnect must atomically revoke the lease and release held inputs before human delivery. Evidence must cover existing apps on the actual desktop with unchanged human cursor and focus. Multiple GUI workers remain separately gated.

## Verification on Boran

- `python3 crates/pill/tests/pointer_niri.py [SCALE]` (checked at 1 and 1.5) runs the pointer against a GTK window in a private Niri: exact clicks and drags, accents, emoji and shortcuts, marks, the user's mouse taking over mid-stroke, Stop all and a window change.
- The model configured on this computer (Gemini Helium, medium) received Dive's instructions and a misheard request in a private Niri with the installed Vivaldi and an empty profile. It opened a tab, went to Kleki, drew the cat shown in the Dive guide, undid parts it did not like and redrew them in about two and a half minutes.
- `cargo test --locked -p delulu-computer --lib` passed nine tests, including malformed events, token invalidation, same-process focus, bounded buffers and color conversion. A private Wayland socket-pair fixture delivered fractional drag events and a button release on simulated mid-drag revocation.
- `cargo test --locked -p delulu-computer --test nested -- --ignored` passed with stock Niri under private Xvfb, a temporary home and a private D-Bus session. Two synthetic GTK windows verified background capture, nonuniform PNG pixels, unchanged foreground focus and clipboard, gesture refusal, target loss and stop. Requires Niri, Xvfb, xauth, dbus-run-session, Zenity and wl-clipboard.
- Strict Clippy passed for all targets of this crate. No live desktop input, live content capture or Mac testing was performed. The fixture and nested test establish protocol behavior only.
