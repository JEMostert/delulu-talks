# Delulu Dive

## Connect T3 Code

Dive always works with **Full access** and never pauses for approvals. Its model can run tools, change files and operate the computer as soon as you ask. Nearby voices can be picked up too, so stop listening when others are talking.

1. Open T3 Code on this computer. In **Dive**, choose **Connect T3**, then **Copy code and open T3**. Delulu puts a private, single-use code on your clipboard for five minutes and opens T3's sign-in page.
2. Paste the code into **Sign-in code**, choose **Full access** and approve. T3 preselects Auto. A narrower choice is refused with an explanation.
3. Return to Delulu and choose your model.

While the approval is pending, **Copy code again** puts the same code back on the clipboard and **Open the page again** shows the same page. Delulu says so when something else replaces the code. An expired code needs a new connection.

Assisted sign-in uses the installed Arch T3 Code desktop bundle on Wayland and requires `wl-clipboard`. Delulu checks the local T3 runtime and uses its bundled CLI to request `orchestration:read`, `orchestration:operate`, `settings:write` and `source-control:write`. T3 only lets a code with the last two approve Full access. Delulu marks the clipboard content sensitive. Other apps with clipboard access may still see it. The code never reaches the window. Delulu releases its selection and requests revocation of any unused code when sign-in finishes or is cancelled.

After an Arch package upgrade, the T3 process may still own an older database schema. Delulu uses the running server’s original root-owned application archive for the pairing CLI if it is still open. If unavailable, restart T3 before retrying. Delulu does not migrate the T3 database.

For other setups expand **Sign in by hand** and use the local loopback MCP endpoint. If you have the T3 CLI, `t3 auth pairing create --scope orchestration:read --scope orchestration:operate --scope settings:write --scope source-control:write --ttl 5m` creates a short-lived sign-in code. Use the credential itself. A T3 Connect relay address or a device pairing link will not work in the sign-in field.

## Use Dive

1. Choose one **Model**. It talks with you and does the work. The list comes from the connected server and includes effort choices where available. A fast model that can use tools feels best.
2. Choose **Start listening**. One press shows the desktop pearl on supported Wayland desktops and opens the microphone, waiting for the speech model if it is still loading. You can also type a message at any time, or record once and review the transcript before sending.
3. Speak naturally and pause. Try “Find my Niri computer thread in T3 Code and open it.” Keep talking while a job runs: correct it, ask something, or add the next request. The pearl shows a short text box or card, silently. The app keeps the full reply. **Show replies under the pearl** hides or shows the desktop text. A live microphone indicator remains visible either way.
4. **Stop listening** closes the live microphone and discards unfinished speech. Already sent requests can finish. **End Dive** also clears the local conversation display and requests interruption of the active T3 turn. **Stop all** also cancels local work. Check for partial effects before retrying interrupted actions.

**Live listening continues when you close the window.** Nearby voices can be picked up. Dictation takes over the microphone and listening resumes when it is done. Losing the desktop pearl, a reported session lock or an emergency stop also ends capture. The app never starts live listening at login. To end Dive from a terminal use `delulu-talks --end-dive`. The app installs no shortcut and changes no compositor settings.

## How Dive works in your apps

Dive asks the model to use code first for each step, including spoken requests and follow-ups. It checks for a tool, app command, API or file operation that can do the work directly. It checks results the same way when possible. Opening or switching apps can still change your focus.

If a step needs shared input, Dive prefers a reliable keyboard shortcut and uses the mouse only when needed. For example, ask “Open Kleki and draw a cat.” Dive can open the address directly and use the mouse for the drawing. On Niri, the oyster shows the click point. Dive checks the canvas after each action.

![A cat drawn by Dive in Vivaldi](assets/dive-pointer-kleki.png)

- **Your mouse is shared.** While Dive clicks or draws, it moves your real cursor and brings the window to the front. Move your mouse and Dive lets go at once. Dive is instructed to stop there and tell you how far it got. Switching windows, **Stop all** and a session lock also make it let go.
- **It can point things out.** Ask “Where do I download this?” and Dive can put a ring, an arrow or a short label on your screen without touching the mouse. Clicks go through these marks.
- **It sees the window in front.** Pictures of that window go to the model you chose. Anything lying over the window, such as a notification, is in the picture too.

## One chat and a queue

Everything you say goes to one T3 Code thread, and the model in it does the work itself. There is no second model to brief, wait for and summarize, so a request takes one model turn.

- **Say the next thing right away.** Each message is sent at once. T3 hands it to the turn in progress, so “no, the other one” and “stop” arrive between two steps. A separate request waits its turn. If T3 cannot hand a message over, it lines it up behind the current turn. Up to 16 can wait, and Dive shows how many do.
- **First words come early.** Short remarks such as “I’m on it” appear while the work continues. The last message always stays in the chat.
- **Long local jobs run beside the chat.** Dive can put transcriptions, project tests, drafts and action items in the [Tasks queue](assistant.md), which has its own 16 waiting places and two workers. It announces the end of any job in that queue. That announcement stays on this computer and uses no model turn.
- **Stop this job** ends the current turn and takes back the waiting requests first. Listening goes on. Your next message waits until the stop has gone through.

Builds before the 1.9 release saved a Conversation and an Actions model. Dive keeps the Actions model with its effort and rewrites `dive-models.json` when it connects.

## How a turn works

- The microphone streams locally. WebRTC voice detection runs in 20 ms frames with a short pre-roll. Delulu waits for 1.2 seconds of quiet by default. Change **Pause before sending** in **Dive settings** from 0.8 to 3 seconds. Silence alone creates no request. A minute without a pause stops capture and discards the unfinished segment.
- Local speech recognition sends completed text to the thread. Audio stays on the device. Live speech skips manual transcript review. A bounded buffer keeps recording independent of transcription. Overload stops capture instead of silently dropping part of a request.
- The model can stay quiet, answer, display a card or do the work. Incomplete thoughts and overheard conversation should produce a quiet response. This decision depends on the selected model. It can misinterpret speech or background voices.
- The first request of a new chat starts a persistent No project thread and carries Dive’s standing instructions along. No setup turn is needed.
- Delulu follows the actual run IDs in the thread. A repeated request after a lost connection carries the same ID, so T3 never starts it twice. Check T3 before retrying uncertain deliveries.
- The instructions forbid deleting, overwriting, publishing, buying or messaging anyone unless you asked for it. This is a model instruction, not a sandbox: the thread runs with Full access and never asks for approval. If the model still asks something in T3 Code itself, Dive links to it. The desktop shows a short excerpt of a reply for 12 seconds. The app keeps up to 60 messages in memory.

T3 and the selected providers receive conversation text, jobs and results, and can keep their histories. The local client accepts only loopback HTTP and uses OAuth with PKCE. With **Remember sign-in in my keyring** enabled, Delulu stores the bearer token through Secret Service (`secret-tool` from `libsecret`). Only the local address, T3 environment ID and a random keyring reference go in `delulu-talks/dive-connection.json`. Delulu tries the saved grant automatically for the matching installation and address. It waits for T3 to start, and a T3 restart does not end the connection. A locked keyring, expired grant or changed installation may require another sign-in. If storage is unavailable or turned off, sign-in lasts until Delulu quits. The model, its effort and the pause length are saved in `delulu-talks/dive-models.json` in the user config directory. **New chat** or a model change starts a fresh thread on the next request. Ending Dive alone keeps the thread for reuse. Disconnecting removes the saved reference and requests keyring deletion and token revocation. T3 must be running to use the connection.

## Other ways to use Dive

| Command | Effect |
| --- | --- |
| `delulu-talks --dive-live` | Toggle continuous listening with an approved T3 connection, a chosen model and a visible desktop pearl. |
| `delulu-talks --dive` | Toggle a one-shot recording for review, or stop live listening if active. |
| `delulu-talks --dive-check` | Start or reuse a session and check local work. |
| `delulu-talks --end-dive` | End the session without raising the window. |
| `delulud stop-all` | Stop Dive and local Assistant work. |

Without T3, try `save draft Call Alex tomorrow`, `action items We will book the room` or `status`. Local recordings require review. [Assistant and Tasks](assistant.md) and [Computer](niri-computer.md) remain available under **Settings → Advanced tools**. Talks, Voice and FM have their own controls. T3 can also use the separate [Delulu MCP server](delulu-mcp.md).

## Verification on Boran

- The installed T3 server binary in a disposable profile accepted the native client's OAuth flow and MCP version 2025-06-18. Its catalog returned four Codex and six Claude models. No user account authorization or live thread message was needed for that check.
- Assisted sign-in ran against the installed T3 binary in a disposable profile with a simulated browser decision, a private Niri clipboard and a temporary Secret Service keyring. Supervised and Auto both reopened without another browser approval. Read only was rejected before model selection. Disconnect removed the keyring item. Cancelling preserved a newer clipboard selection. The connection and model dialogs were exercised at 980 × 620 and 1180 × 760 with simulated IPC.
- The nightly T3 CLI from December 26 refused the database owned by the December 23 server. The matching CLI passed a read-only live check. The older server and CLI passed assisted pairing with a disposable database and private clipboard.
- A private Niri and PipeWire session with generated speech, Parakeet and a scripted T3 server exercised the single chat: settings with two models became one, a message sent while a turn was starting was merged without an error, a steered question was answered halfway, and **Stop this job** went through before the next request was sent. A queued transcription was announced without a model turn. Dictation paused and resumed listening, a lost T3 session was reopened, and Stop all took back the waiting request before it interrupted the running one and released the microphone. This verifies the mechanism, not a provider’s judgment or room acoustics.
- A private Niri, PipeWire and installed T3 server covered the approval-free flow. One press from a closed session opened the pearl and microphone. Dictation paused listening and it resumed afterwards. Stop all during that pause kept the microphone off. A lost T3 session was reopened without repeating the message. The thread launched with Full access. The one-time code was copied, replaced and copied again, an Auto approval was refused, a Full access approval was accepted and the code then left the clipboard.
- Run `cargo test --locked -p delulu-audio -p delulu-dive -p delulu-talks -p delulu-pill -p delulu-daemon -p delulu-computer` and `bun test ui`. After a Linux build run `python3 crates/pill/tests/dive_niri.py --app target/release` and `python3 scripts/test-dive-speech.py` for the desktop and one-shot speech checks. The latter requires installed Parakeet Ultra Q8 and Supertonic models.

The code-first update passed 453 Rust tests (8 ignored, excluding the four llama.cpp crates), 64 UI tests and strict Clippy for Dive and Talks. Tests check the instructions on initial and follow-up requests for both voice and text. A CLI check with a simulated Niri socket and no display confirmed that links, files and directories go straight to the desktop handler. These checks cover what Dive sends and what the CLI does. The model still chooses the method for each step.

The single-chat build passed 452 Rust tests (8 ignored, the four llama.cpp crates left to CI) and 64 UI tests. Its release binaries passed the desktop, pointer and one-shot speech checks, and the Arch, DEB and RPM packages passed inspection. The model configured on this computer (Gemini Helium, medium) got Dive’s instructions with a misheard spoken request in a private Niri and drew a cat in Kleki in about two minutes. With a read-only file system it also stayed quiet on overheard speech, ignored a quoted instruction to delete files and asked before clearing “old stuff”. The user's own T3 sign-in was not part of these checks.

The Talks hotkey build passed 433 Rust tests across 19 packages (7 ignored) and 60 UI tests. Strict Clippy, TypeScript, formatting and the web build passed. Isolated Niri verified intentional focus by window ID and title, click-through overlays, hidden startup and stop. Release one-shot speech staged a local transcript without submitting it. Arch, DEB and RPM packages passed inspection. Live provider decisions, messaging a real thread, the physical microphone and macOS remain untested.
