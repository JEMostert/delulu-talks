# Assistant and Tasks

Talks keeps its hotkey, microphone, pearl and insertion path. For manual workflows, open **Settings → Advanced tools → Assistant** and type or record. Review the text and choose an action before **Send to Tasks**. Recording ends after 55 seconds. Starting dictation discards an unfinished Assistant recording. The spoken reply option reads a short English status while Tasks is open. It requires the installed Voice model and never reads the task contents aloud.

## A meeting with project tests

1. Choose **Meeting report**. Enter absolute paths to a local 16 kHz mono PCM16 WAV and a trusted Cargo project with a lockfile. Only authorize code you are willing to run under your account.
2. Optionally name the workflow. Delulu saves its two paths, with no automatic trigger or standing permission. Say or type `Run workflow Monday sync` for a saved workflow named Monday sync, then review the paths and confirm trust again.
3. Two workers can transcribe and run tests concurrently. Transcription streams chunks of up to 15 seconds through the local speech engine, preferring quiet boundaries and yielding between chunks to dictation. The limits are three hours of input, 256 KiB of transcript and 30 minutes per worker. English and Dutch phrase matches identify **possible** commitments for review. The detector can miss or misclassify action items.
4. The report waits for the transcript, action items and a successful Cargo exit. The saved Markdown includes all three. Tasks shows the absolute path after a byte-for-byte readback. A failed prerequisite blocks the report. Review the failure and cancel dependent steps before resubmitting. For **Write in an editor**, use **Save as file** when [independent input](niri-computer.md) is unavailable.

## Ownership and privacy

The default desktop app hosts the daemon API in process, keeping dictation and FM in the app. A separately running `delulud daemon` can own the task queue instead. The existing opt-in `DELULU_DAEMON=1` mode also runs dictation there, with its existing FM limitation. Demo mode has no real tasks. No service is enabled at install time.

- Up to 16 waiting tasks include blocked and paused work. The separate worker limit defaults to two and can be set from one to eight. Oldest eligible work starts first, skipping busy resources. One task at a time may use a canonical project path or the meeting speech lane. Each draft gets a unique destination.
- Pause waiting work or restart a paused read-only step. Running tests and writes can be cancelled but cannot be resumed. Cancellation keeps ownership until the worker exits. A speech chunk already in the engine can finish. A write that already committed can still succeed. Stop all cancels work and invalidates previews. A Linux session lock reported by logind also stops work. Lock monitoring depends on logind reporting `LockedHint`.
- Queue state lives in `$XDG_DATA_HOME/delulu-talks/assistant` (normally `~/.local/share/delulu-talks/assistant`). A single writer locks this private directory and atomically replaces a synced JSON file before dispatch. Restart marks running work interrupted and puts waiting work on pause. Review partial effects before resubmitting. Cargo runs in its own process group. A supervisor watches the daemon's pipe and kills that group on loss. A test that deliberately creates another session can escape the group.
- Submitted inputs, results, errors and paths are local plaintext. No audio, screenshots or window titles are added to the queue. Keep up to 100 finished entries plus prerequisites still in use, separately from Talks history. **Clear finished** leaves active prerequisites, saved workflow paths and exported Markdown files in place. Forget named workflows separately.
- Cargo runs `cargo test --offline --locked` with two build jobs, with no speech-to-shell conversion. Cargo's offline flag limits dependency fetching. Project tests and build scripts run with your permissions and can access files, the network or desktop. Delulu provides no sandbox for untrusted code.

## Local clients

Linux packages ship `delulud` alongside the existing `delulu` voice CLI. Use the same user account as the app. The Unix socket is `$XDG_RUNTIME_DIR/delulu-talks/daemon.sock`, mode 0600, with peer UID checks. **Processes under your account are trusted clients.** They can read task data, request window previews and explicitly authorize project tests. There is no network listener. Keep private text out of process arguments by using standard input.

```sh
delulud tasks
delulud tasks @stdin <<'JSON'
{"op":"submit","job":{"kind":"actions","text":"I will send the notes on Friday."}}
JSON
delulud tasks '{"op":"workers","count":2}'
delulud stop-all
```

For a global emergency key, a Niri user can add a free binding such as the following to their own binds block. Delulu leaves desktop configuration alone.

```kdl
Mod+Shift+Escape allow-inhibiting=false repeat=false { spawn "delulud" "stop-all"; }
```

Programmatic clients send one JSON object per line. Start with `{"id":1,"method":"hello","params":{"protocol":1,"client":"local-agent"}}`, then `{"id":2,"method":"assistant.call","params":{"request":{"op":"list"}}}`. Read `result.response` or `error.message`. The CLI accepts the inner request. Poll list for progress. A submission returns the same snapshot with `submitted` IDs in dependency order. A lost response is ambiguous. Check history before retrying.

| Operation | Fields |
| --- | --- |
| `submit` | `job` with `kind` and `text` for draft, actions or editor, or `path` for transcribe or tests. Optional `depends` array of earlier IDs. Tests require top-level `trusted: true`. |
| `workflow` | `audio`, `project`, `trusted: true`, optional `remember` name |
| `pause`, `resume`, `cancel`, `save` | `id`. Save converts an eligible editor handoff to a file. |
| `list`, `result` | List includes previews. Request result by `id` for complete text and diagnostics. |
| `workers`, `forget` | Worker `count` or workflow `name`, respectively |
| `clear`, `stop_all` | No arguments |
| `computer`, `capture`, `gesture` | [Niri capability and verification record](niri-computer.md). Production gestures are refused. |

## Verification on Boran

The Delulu maintenance build passed 396 Rust tests across 18 packages and 55 UI tests. Seven Rust tests were marked ignored in that run. The separate checks covered the four performance fixtures, nested Niri and the migration crash helper. The large FM model smoke test was skipped. Strict Clippy passed for 15 packages. UI type checking, formatting and the production build passed. See the [performance record](maintenance.md).

The release speech check passed with a synthesized meeting, local transcription, concurrent Cargo tests, action items and report readback. Local, unsigned 1.9.0 DEB, RPM and Arch bundles retained the package identities and contained the launcher, all five binaries and the update helper. The unpacked Arch app opened a window titled Delulu under private Xvfb and saved a CLI draft into a temporary profile. No system installation, upgrade or cross-distribution runtime testing was performed.

The Rust queue and daemon tests cover capacity, dependencies, exclusivity, pause, stop, process death, restart, cancellation, real passing and failing Cargo fixtures, private storage and draft verification. The UI tests cover structured requests, review and handoffs. Headless checks in both themes used synthetic IPC. [Niri dictation](niri-dictation.md) and [Computer](niri-computer.md) have separate isolated tests. No physical microphone, live portal approval, physical takeover or macOS testing was performed.

With built binaries, installed Supertonic 3 and Parakeet Ultra models, Cargo and ffmpeg, run the speech smoke test from the project root. It synthesizes a short meeting in a temporary directory, submits through the CLI, runs real tests concurrently and checks the action item and test result in the saved file. It uses no microphone or audio player.

```sh
DELULU_BIN_DIR=target/release python3 scripts/test-assistant.py
```
