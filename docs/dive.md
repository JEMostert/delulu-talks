# Delulu Dive

Open **Dive** and choose **Start Dive**. A single pearl appears at the top center of a compatible Wayland desktop. It leaves the keyboard and pointer with the app you're using. Starting a session leaves the mic off.

![A native preview with simulated levels, from idle through listening, thinking, speaking and completion](assets/dive-pearl.webp)

## Try it locally

1. Choose **Record**, speak, then **Finish & review**. Or type a request. Review the text and choose **Run locally** or the matching action.
2. Try `save draft We’ll book the room tomorrow`, `action items We will email the agenda on Friday` or `status`. Local commands have a fixed grammar. A draft goes to a private file and Delulu reads it back before reporting success. Open **Tasks** for the full result.
3. Turn on **Speak replies** to hear short responses with the local Voice model. **Desktop captions** shows a short line under the pearl. Both start off. Anyone nearby can hear or see them when enabled.
4. Choose **End Dive** to stop its microphone, speech and overlay, clear the view and request interruption of its active T3 turns. Submitted local tasks remain in **Tasks**. Use **Stop all tasks** or `delulud stop-all` to cancel those too. Check for partial effects before retrying interrupted work.

The pearl glows aqua while listening. Its ripples follow the recording level. Violet means thinking, rose means speaking, amber calls for review, green signals a reply and red indicates an error. Speech playback uses a separate animated pulse. The desktop helper rests after idle transitions. Set `DELULU_PILL_REDUCE_MOTION=1` before launching Delulu to disable desktop animation. The app follows the system motion preference. The optional native caption uses the bundled Latin font subset.

**Talks** keeps priority. Starting dictation discards unfinished Dive audio and stops spoken replies. A recording expires after a minute. Recording and transcription use the local Assistant speech path. Nothing goes to the clipboard, typing pipeline or dictation history. Local tasks have their own persistent history. Recording never sends a message automatically.

## Shortcuts

The existing launcher name is retained for package compatibility. Bind any of these commands with your compositor if desired. Delulu does not install these bindings.

| Command | Effect |
| --- | --- |
| `delulu-talks --dive` | Toggle recording and stop to review. Open Dive for the staged transcript. Requires a ready speech model and a visible desktop pearl. If the model is still loading, wait for Talks to be ready and press again. |
| `delulu-talks --dive-check` | Start or reuse a Dive session and check the queue. Works with the window hidden. |
| `delulu-talks --end-dive` | End Dive without bringing the window forward. |

The desktop helper reports readiness after a compositor frame callback. If it disappears during capture, recording stops. Without a compatible layer surface the pearl stays in the app. In that case leaving the page also stops recording. A reported session lock or global stop ends Dive.

## Connect T3 Code

1. Start a local T3 server with [outside agent access](https://t3.codes/docs/outside-agents). Use the MCP address in **Sharing & access** or the output of `t3 mcp url`. Closing the T3 window works only while its server remains available.
2. Choose **Connect T3** and paste the local address, for example `http://127.0.0.1:3773/mcp`. Approve the connection in the system browser. Delulu requests read and operate access using [MCP authorization](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization) with PKCE. It accepts loopback HTTP only, disables redirects and proxies, and keeps the token in native memory. Cancel a pending connection in Dive. Disconnect discards access locally and attempts revocation.
3. Choose **T3 Main** for a job or **Companion** for a question. Review each message before sending it. The first message to each destination creates its own supervised **No project** thread. T3 chooses the model. Review approvals in T3. The provider may be remote and T3 may keep the conversation.
4. While Main works, ask Companion for a checklist. It gets the question, Main's working state and numeric queue counts. Dive does not forward the Main transcript or local task contents. Companion runs in plan mode with an instruction to converse only. Its T3 permissions can still allow tools. A reply with two or more Markdown task lines becomes an interactive checklist in Dive. Up to 12 items are interactive. Marks stay local to the reply. The UI renders text and predefined cards without executing returned HTML.
5. Ending Dive retains the thread IDs in memory for reuse. **Manage T3 → Detach threads** starts fresh on the next send. Disconnecting or quitting also drops the IDs. T3 history remains in T3.

The native client uses the public [Streamable HTTP transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports). A separate supervised thread keeps Companion available during Main's run without depending on T3's internal side-chat UI. It has its own context. Dive tracks exact run IDs and reads completed assistant messages only. A timeout or disconnect can leave work running in T3. Inspect the thread before repeating any request. An interruption request cannot undo a completed action.

**The other direction is optional.** For T3 to use Delulu's own task or observation tools, configure the [Delulu stdio MCP server](delulu-mcp.md) in the host with the required grants. Connecting Dive to T3 does not register tools or grant desktop access. Independent agent input remains gated as described in [Computer on Niri](niri-computer.md).

## Verification

- `cargo test --locked -p delulu-dive -p delulu-talks -p delulu-pill -p delulu-daemon` covers the callback, a loopback OAuth and MCP fixture, thread separation, stale replies, local commands, the renderer and stdio transport. A disposable T3 server also returned its real discovery metadata and accepted the client registration. No live account, provider turn or browser consent was used.
- `bun test ui` covers message review, checklists, escaping, voice states and concurrent results. Isolated Chromium checked both themes, the minimum window size, the FM player, approval changes and cancellation with simulated IPC.
- After building the Linux binaries, run `python3 crates/pill/tests/dive_niri.py --app target/release` with Niri, Xvfb, D-Bus and Python GTK installed. The private compositor checks a focused entry, empty input regions, changing levels, reduced motion, helper readiness, hide/show, cold and second launches, end and CLI stop. This tests the overlay only. It establishes no guarantee of independent desktop control.
- `python3 scripts/test-dive-speech.py` uses installed model files, a new PipeWire server with one virtual sink and the policy-only WirePlumber profile. A generated sentence passed through the release app, microphone meter, native pearl and Parakeet transcription to review. The queue stayed empty, captions stayed off and CLI Stop all released the second recording. This did not test a physical microphone or speakers.
- The Linux build passed 411 Rust tests across 19 packages and 61 UI tests. Seven Rust tests were marked ignored in that run. The separate isolated Computer test also passed. Strict Clippy, TypeScript, formatting and the production web build passed. DEB, RPM and Arch bundles were inspected locally, including the launcher and five executables. No installation, publishing, live compositor changes or Mac testing took place.
