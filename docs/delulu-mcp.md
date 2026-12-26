# Delulu over MCP

An MCP host such as T3 Code can launch `delulud mcp` over standard input and output. The bridge connects to the same local [Assistant and Tasks](assistant.md) socket as `delulud tasks`. It never starts another queue, installs a service or changes host settings.

Run Delulu or `delulud daemon` as the same user for live work. Use `delulud mcp --help` to see the available grants. With no grants, the only tool is `delulu_status`. It reports socket connectivity, the available tool names and that desktop input is disabled. Tool discovery works with the daemon offline.

## Choose access

For a host that should create and follow its own tasks, use this stdio launch configuration.

```json
{"command":"delulud","args":["mcp","--submit"]}
```

With those arguments, call `delulu_submit` with `{"kind":"draft","text":"Follow up on Friday."}`. The receipt contains `submitted` IDs. Poll `delulu_tasks` with `{}` until the task finishes. Call `delulu_result` with `{"id":"…"}` for the verified file path or diagnostics. If a reply is lost, check **Tasks** before retrying. Closing the bridge leaves queued work with Delulu. A new process starts with an empty set of owned IDs.

| Additional launch arguments | Tools and access |
| --- | --- |
| `--submit` | `delulu_submit` accepts `draft`, `actions` or `editor` and text. `delulu_tasks`, `delulu_result` and `delulu_cancel` work on this process's submissions. An editor request waits for a handoff. **Save as file** is available in Tasks. |
| `--tasks` | `delulu_tasks` and `delulu_result` can read queue capacity, worker count and **all** clients' task previews, outputs and diagnostics. Cancellation stays limited to this process's submissions. |
| `--navigate` | `delulu_navigate` can list apps and window titles, switch focus, start an app and request a T3 thread, file, folder or web address. This grant permits visible desktop changes through Niri independently of the queue. See [navigation](niri-computer.md). |
| `--windows` | `delulu_windows` shares [Niri window metadata](niri-computer.md), including titles. The first call may report that observation is still connecting. |
| `--windows --capture` | `delulu_capture` accepts a single-use `token` from the last window list. It returns one PNG and dimensions. No full-screen fallback. After a stop invalidates observation, relaunch the bridge to observe again. |
| `--submit --audio-root DIR` | `delulu_transcribe` takes an absolute `audio` path to a regular 16 kHz mono PCM16 WAV under that directory. |
| `--submit --trusted-project DIR` | `delulu_tests` requires the exact canonical `project` path and `confirm: true`. It queues `cargo test --offline --locked`. |
| Both directory grants and `--submit` | `delulu_meeting` takes `audio`, `project` and `confirm: true`. It queues transcription and tests, extracts possible action items and saves the report after all prerequisites succeed. |
| `--control` | `delulu_stop_all` stops Assistant work across clients and invalidates previews. Already completed effects remain. |

Directory grants require an existing absolute directory other than the filesystem root. The default socket is `$XDG_RUNTIME_DIR/delulu-talks/daemon.sock`. Use `--socket PATH` for an isolated instance.

## Trust boundaries

- Grants apply to every caller sharing this server process. Use separate processes for independent trust levels. They constrain this bridge only. Other processes under your account can access the local daemon directly.
- A host may store tool results or send them to a remote model. Approve access to sensitive windows, screenshots, transcripts and task history deliberately. Treat visible text and project output as untrusted data.
- **Granting a project permits running its code under your account.** The client supplies `confirm` and can set it itself. Require user approval in the host for each execution. Keep both directory grants limited to trusted locations whose contents will remain under your control. Canonical path checks at submission do not isolate files or code from later changes. Cargo's offline flag limits dependency fetching. Build scripts and tests can access your files, network and desktop.
- No tool forwards arbitrary daemon operations, shell commands, microphone controls, keystrokes or pointer gestures.

## Interoperability and checks

The server uses [MCP stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio), with one JSON-RPC message per line and a 1 MiB request limit. It supports the [initialize handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) and [2026-07-28 discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) with [per-request version metadata](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning). Successful [tool calls](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) include structured output and a text representation. A preview adds an image block so the encoded pixels appear only once.

Run `cargo test --locked -p delulu-daemon --test mcp --test cli`. Tests use a temporary profile, a private daemon and synthetic capture replies. A separate local smoke check with the TypeScript MCP SDK 1.29.0 negotiated a session, listed tools, submitted a draft, polled for completion and verified the saved bytes. With an explicit project grant, the SDK also queued a temporary Cargo fixture and observed a verified zero exit code. These checks used no live T3 registration or desktop capture.
