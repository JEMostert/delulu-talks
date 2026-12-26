# Delulu Dive

Open **Dive → Connect T3**. Delulu fills in the address from the local T3 runtime when available. Check it against **Sharing & access** in T3 Code, then choose **Open approval**. Approve access in the browser and return to Delulu.

1. Choose **Conversation** for understanding speech, following the conversation and writing short on-screen replies. Choose **Actions** for using tools. Each list comes from the connected server and includes effort choices where available. Save both choices.
2. Choose **Start Dive**. The desktop pearl appears on supported Wayland desktops. The microphone stays off until you choose **Start listening**. You can also type a message or use **Record once** to review one local transcript before sending.
3. Speak naturally and pause. Try “Find my Niri computer thread in T3 Code and open it.” You can ask a question while a job runs. The pearl shows a short text box or card, silently. The app keeps the full reply. **Show replies under the pearl** hides or shows the desktop text. A live microphone indicator remains visible either way.
4. **Stop listening** closes the live microphone and discards unfinished speech. Already sent requests can finish. **End Dive** also clears the local conversation display and requests interruption of both active T3 turns. **Stop all** also cancels local work. Check for partial effects before retrying interrupted actions.

**Live listening continues when you close the window.** Nearby voices can be picked up. Start dictation to take over the microphone. Losing the desktop pearl, a reported session lock or an emergency stop also ends capture. The app never starts live listening at login. To end Dive from a terminal use `delulu-talks --end-dive`. The app installs no shortcut and changes no compositor settings.

## How a turn works

- The microphone streams locally. WebRTC voice detection runs in 20 ms frames with a short pre-roll. Delulu waits for 1.2 seconds of quiet by default. Change **Pause to send** in **Dive models** from 0.8 to 3 seconds. Silence alone creates no request. A minute without a pause stops capture and discards the unfinished segment.
- Local speech recognition sends completed text to Conversation. Audio stays on the device. Live speech skips manual transcript review. A bounded buffer keeps recording independent of transcription. Overload stops capture instead of silently dropping part of a request.
- Conversation can stay quiet, answer, display a card, stop work or request an action. It receives recent context through its own T3 chat. Incomplete thoughts and overheard conversation should produce a quiet response. This decision depends on the selected model. It can misinterpret speech or background voices.
- An explicit job goes to Actions. Work runs in order. The result goes back to Conversation for a concise answer. Delulu ignores new job or stop blocks in the response to a result. It displays predefined text, lists, values and bars. It never evaluates model markup, invokes speech synthesis or passes a transcript to a shell.
- Each role uses its own No project thread. The conversational role uses plan mode with instructions to avoid tools. T3 can still expose tools in that mode. Actions defaults to T3 approvals. **Automatic** lets T3 use tools and change the computer without asking each time. Use approvals when consequences matter. Tool permissions come from T3. The displayed reply is limited to a short excerpt for 12 seconds. The app keeps up to 60 messages in memory.

T3 and the selected providers receive conversation text, jobs and results, and can keep their histories. The local client accepts only loopback HTTP and uses OAuth with PKCE. The authorization is held in memory. Model choices, effort, permission mode and pause length are saved in `delulu-talks/dive-models.json` in the user config directory. Reconnect after quitting Delulu. **New chat** or a model or permission change starts fresh threads on the next request. Ending Dive alone keeps thread IDs for reuse. Disconnecting attempts token revocation. T3 must be running to use the connection.

## Other ways to use Dive

| Command | Effect |
| --- | --- |
| `delulu-talks --dive-live` | Toggle continuous listening with an approved T3 connection, configured models and a visible desktop pearl. |
| `delulu-talks --dive` | Toggle a one-shot recording for review, or stop live listening if active. |
| `delulu-talks --dive-check` | Start or reuse a session and check local work. |
| `delulu-talks --end-dive` | End the session without raising the window. |
| `delulud stop-all` | Stop Dive and local Assistant work. |

Without T3, try `save draft Call Alex tomorrow`, `action items We will book the room` or `status`. Local recordings require review. [Assistant and Tasks](assistant.md) and [Computer](niri-computer.md) remain available under **Settings → Advanced tools**. Talks, Voice and FM have their own controls. T3 can also use the separate [Delulu MCP server](delulu-mcp.md).

## Verification on Boran

- The installed T3 server binary in a disposable profile accepted the native client's OAuth flow and MCP version 2025-06-18. Its catalog returned four Codex and six Claude models. No user account authorization or live thread message was needed for that check.
- A private Niri and PipeWire session with generated speech, Parakeet, a test webview and a scripted MCP server exercised two successive utterances. Silence sent nothing. The first scripted reply stayed quiet. The second handed one job to Actions, returned its result to Conversation and displayed a card. CLI Stop all released the virtual microphone. This verifies the routing mechanism. It does not measure a provider's judgment or room acoustics.
- Run `cargo test --locked -p delulu-audio -p delulu-dive -p delulu-talks -p delulu-pill -p delulu-daemon -p delulu-computer` and `bun test ui`. After a Linux build run `python3 crates/pill/tests/dive_niri.py --app target/release` and `python3 scripts/test-dive-speech.py` for the desktop and one-shot speech checks. The latter requires installed Parakeet Ultra Q8 and Supertonic models.

The silent build passed 427 Rust tests across 19 packages (7 ignored) and 60 UI tests. Strict Clippy, TypeScript, formatting and the web build passed. Isolated Niri verified intentional focus by window ID and title, click-through overlays, hidden startup and stop. Release one-shot speech staged a local transcript without submitting it. Arch, DEB and RPM packages passed inspection. Live provider decisions, messaging a real thread, the physical microphone and macOS remain untested.
