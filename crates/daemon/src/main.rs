//! `delulud`: the Delulu daemon and its command line client.

mod mcp;

use delulu_daemon::client::{Client, ClientError};
use delulu_daemon::desktop::DesktopPlatform;
use delulu_daemon::instance::{BindError, Instance};
use delulu_daemon::live::Live;
use delulu_daemon::server::{Daemon, Options};
use delulu_proto::api::{ErrorCode, Event, GetStateParams, SubscribeParams, ToggleParams, Topic};
use delulu_proto::state::DaemonMode;
use delulu_store::Store;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "\
usage: delulud <command> [--socket <path>]

commands:
  daemon [--demo] [--still]   serve the API socket (--demo: canned state and a fake
                              engine; --still: demo without background changes).
                              With DELULU_DAEMON=1 the daemon owns dictation: the
                              shortcut, microphone, speech model, cleanup, typing
                              and History. Quit the Delulu app first.
  tasks [JSON]                list local tasks or submit an Assistant request
                              (use @stdin to keep sensitive input out of argv)
  mcp [grants]                serve MCP over stdio (status only by default;
                              see delulud mcp --help for opt-in tools)
  desktop <action> [NAME]     get around a Niri desktop: go NAME, windows, focus ID,
                              apps [NAME], thread LINK, open TARGET (prints JSON)
  pointer <action>            use the visible pointer in the window in front:
                              look [ID], move X Y, click X Y [left|right|middle]
                              [COUNT], drag JSON, scroll X Y CLICKS, type TEXT,
                              key CTRL+L, mark JSON [SECONDS]. Use @stdin for
                              drag, type and mark. Prints
                              JSON with a new picture of the window.
  stop-all                    emergency stop for all Assistant work
  state                       print the state snapshot as JSON
  toggle                      start or stop dictation
  press / release             forward the dictation key down / up (live daemon)
  events [<topic>…]           print events as they arrive (default: all topics)

The socket defaults to $XDG_RUNTIME_DIR/delulu-talks/daemon.sock.";

struct Args {
    command: String,
    socket: Option<PathBuf>,
    demo: bool,
    still: bool,
    rest: Vec<String>,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        command: String::new(),
        socket: None,
        demo: false,
        still: false,
        rest: Vec::new(),
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                parsed.socket = Some(args.next().ok_or("--socket needs a path")?.into());
            }
            "--demo" => parsed.demo = true,
            "--still" => parsed.still = true,
            _ if matches!(parsed.command.as_str(), "mcp" | "pointer") => parsed.rest.push(arg),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            _ if parsed.command.is_empty() => parsed.command = arg,
            _ => parsed.rest.push(arg),
        }
    }
    if parsed.command.is_empty() {
        return Err("missing command".into());
    }
    if (parsed.demo || parsed.still) && parsed.command != "daemon" {
        return Err("--demo and --still only apply to `daemon`".into());
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--assistant-cargo-worker") {
        delulu_daemon::assistant::supervisor()
    }
    let mut raw = std::env::args().skip(1).peekable();
    match raw.peek().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("delulud {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h" | "help") | None => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let args = match parse(raw) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("delulud: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.command == "mcp" {
        return mcp::serve(args.socket, &args.rest);
    }
    if args.command == "desktop" {
        return match desktop(&args.rest) {
            Ok(value) => {
                println!("{value}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("delulud: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let socket = match args
        .socket
        .clone()
        .map(Ok)
        .unwrap_or_else(delulu_daemon::default_socket)
    {
        Ok(socket) => socket,
        Err(e) => {
            eprintln!("delulud: {e}");
            return ExitCode::from(2);
        }
    };
    let result = match args.command.as_str() {
        "daemon" => return daemon(socket, &args),
        "tasks" | "stop-all" | "pointer" => tasks(&socket, &args),
        "state" => state(&socket),
        "toggle" => toggle(&socket),
        "press" | "release" => dictation_key(&socket, args.command == "press"),
        "events" => events(&socket, &args.rest),
        other => {
            eprintln!("delulud: unknown command {other}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("delulud: {e}");
            match e {
                ClientError::NotRunning(_) => ExitCode::from(3),
                ClientError::Api(e) if e.code == ErrorCode::NotAvailable => ExitCode::from(4),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

fn daemon(socket: PathBuf, args: &Args) -> ExitCode {
    let mut instance = match Instance::bind(&socket) {
        Ok(instance) => instance,
        Err(e @ BindError::AlreadyRunning(_)) => {
            eprintln!("delulud: {e}");
            return ExitCode::from(3);
        }
        Err(e) => {
            eprintln!("delulud: cannot listen: {e}");
            return ExitCode::FAILURE;
        }
    };
    // The daemon path is opt-in until it becomes the default.
    let live = !args.demo && std::env::var("DELULU_DAEMON").as_deref() == Ok("1");
    delulu_daemon::logger::init();
    let opts = Options {
        mode: if args.demo {
            DaemonMode::Demo
        } else {
            DaemonMode::Normal
        },
        script: !args.still,
        ..Options::default()
    };
    let runtime = if live {
        // Engine results, portal signals and clients run side by side.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    };
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("delulud: cannot start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        let listener = tokio::net::UnixListener::from_std(
            instance
                .take_listener()
                .expect("fresh instance has a listener"),
        )?;
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
        eprintln!(
            "delulud: listening on {} ({})",
            instance.path().display(),
            match (args.demo, live) {
                (true, _) => "demo",
                (false, true) => "dictation",
                (false, false) => "normal; dictation stays in the app without DELULU_DAEMON=1",
            }
        );
        let daemon = Daemon::new(opts);
        let mut engine = None;
        if live {
            let store = Store::open_default().map_err(|e| std::io::Error::other(e.to_string()))?;
            let store = Arc::new(store);
            Store::start_daily_pruning(&store);
            let platform = Arc::new(DesktopPlatform::new(Arc::clone(&store)));
            Live::start(daemon.clone(), store, platform.clone());
            engine = platform.speech_sender();
        }
        if !args.demo {
            use delulu_daemon::assistant::{speech, Assistant};
            let service = Assistant::new(speech(engine), daemon.dictation_busy());
            #[cfg(target_os = "linux")]
            tokio::spawn(service.clone().monitor_lock());
            daemon.enable_assistant(service);
        }
        daemon
            .serve(listener, async {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = int.recv() => {}
                }
            })
            .await;
        std::io::Result::Ok(())
    });
    drop(runtime);
    // Removes the socket file while still holding the lock.
    drop(instance);
    match result {
        Ok(()) => {
            eprintln!("delulud: stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("delulud: {e}");
            ExitCode::FAILURE
        }
    }
}

/// One action the user asked for. Names can be passed as several words.
#[cfg(target_os = "linux")]
fn desktop(args: &[String]) -> Result<serde_json::Value, String> {
    use delulu_computer::navigate as nav;
    use serde_json::json;
    let action = args.first().map_or("", String::as_str);
    let rest = args.get(1..).unwrap_or_default().join(" ");
    match (action, rest.trim()) {
        ("windows", "") => Ok(json!({"windows":nav::windows()?})),
        ("apps", "") => Ok(json!({"apps":nav::apps()})),
        ("apps", name) => Ok(json!({"apps":nav::matching(name)})),
        ("focus", id) => {
            let id = id.parse().map_err(|_| "Pass a window ID from windows.")?;
            Ok(json!({"switched":nav::focus(id)?}))
        }
        ("go", name) if !name.is_empty() => nav::go(name),
        ("thread", link) if !link.is_empty() => nav::thread(link),
        ("open", target) if !target.is_empty() => nav::open_target(target),
        _ => Err(
            "Expected go NAME, windows, focus ID, apps [NAME], thread LINK or open TARGET.".into(),
        ),
    }
}
#[cfg(not(target_os = "linux"))]
fn desktop(_: &[String]) -> Result<serde_json::Value, String> {
    Err("Desktop navigation needs a Niri session.".into())
}

fn state(socket: &std::path::Path) -> Result<(), ClientError> {
    let mut client = Client::connect(socket, "cli")?;
    let state = client.call(GetStateParams {})?;
    println!(
        "{}",
        serde_json::to_string_pretty(&state).map_err(|e| ClientError::Protocol(e.to_string()))?
    );
    Ok(())
}

fn dictation_key(socket: &std::path::Path, pressed: bool) -> Result<(), ClientError> {
    let mut client = Client::connect(socket, "cli")?;
    client.call(delulu_proto::api::DictationKeyParams { pressed })?;
    Ok(())
}

fn toggle(socket: &std::path::Path) -> Result<(), ClientError> {
    let mut client = Client::connect(socket, "cli")?;
    let reply = client.call(ToggleParams {})?;
    println!(
        "{}",
        serde_json::to_string(&reply).map_err(|e| ClientError::Protocol(e.to_string()))?
    );
    Ok(())
}

fn events(socket: &std::path::Path, topics: &[String]) -> Result<(), ClientError> {
    let topics = if topics.is_empty() {
        Topic::ALL.to_vec()
    } else {
        topics
            .iter()
            .map(
                |t| match serde_json::from_value(serde_json::Value::String(t.clone())) {
                    Ok(Topic::Unknown) | Err(_) => {
                        Err(ClientError::Protocol(format!("unknown topic {t}")))
                    }
                    Ok(topic) => Ok(topic),
                },
            )
            .collect::<Result<_, _>>()?
    };
    let mut client = Client::connect(socket, "cli")?;
    client.call(SubscribeParams { topics })?;
    client.set_timeout(None)?;
    loop {
        let event = client.next_event()?;
        println!(
            "{}",
            serde_json::to_string(&event).map_err(|e| ClientError::Protocol(e.to_string()))?
        );
        if event.event == Event::ShuttingDown {
            return Ok(());
        }
    }
}

fn pointer(args: &[String]) -> Result<serde_json::Value, String> {
    use serde_json::json;
    use std::io::Read;
    const USAGE: &str = "Expected look [ID], move X Y, click X Y [left|right|middle] [COUNT], drag JSON, scroll X Y CLICKS, type TEXT, key KEYS or mark JSON [SECONDS].";
    let mut args: Vec<String> = args.to_vec();
    if let Some(last) = args.last_mut().filter(|a| *a == "@stdin") {
        last.clear();
        std::io::stdin()
            .take(1024 * 1024)
            .read_to_string(last)
            .map_err(|e| e.to_string())?;
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let n = |v: &str| {
        v.parse::<f64>()
            .map_err(|_| format!("“{v}” is not a number."))
    };
    let whole = |v: &str| {
        v.parse::<i64>()
            .map_err(|_| format!("“{v}” is not a whole number."))
    };
    let act = match args.as_slice() {
        ["look"] => json!({"do":"look"}),
        ["look", id] => json!({"do":"look","window":whole(id)?}),
        ["move", x, y] => json!({"do":"move","x":n(x)?,"y":n(y)?}),
        ["click", x, y, rest @ ..] if rest.len() < 3 => {
            let mut act = json!({"do":"click","x":n(x)?,"y":n(y)?});
            for word in rest {
                match whole(word) {
                    Ok(count) => act["count"] = json!(count),
                    Err(_) => act["button"] = json!(word),
                }
            }
            act
        }
        ["drag", strokes] => {
            let strokes: serde_json::Value = serde_json::from_str(strokes)
                .map_err(|e| format!("Pass strokes as [[[x,y],[x,y]],…]: {e}"))?;
            json!({"do":"drag","strokes":strokes})
        }
        ["scroll", x, y, clicks] => {
            json!({"do":"scroll","x":n(x)?,"y":n(y)?,"clicks":whole(clicks)?})
        }
        ["type", text @ ..] if !text.is_empty() => json!({"do":"type","text":text.join(" ")}),
        ["mark", marks, seconds @ ..] if seconds.len() < 2 => {
            let marks: serde_json::Value = serde_json::from_str(marks).map_err(|e| {
                format!("Pass marks as [{{\"ring\":[x,y,w,h],\"text\":\"…\"}}]: {e}")
            })?;
            let seconds = seconds.first().map_or(Ok(12.), |v| n(v))?;
            return Ok(json!({"op":"pointer","seconds":seconds,
                "act":{"do":"mark","marks":marks}}));
        }
        ["key", keys] => json!({"do":"key","keys":keys}),
        _ => return Err(USAGE.into()),
    };
    Ok(json!({"op":"pointer","act":act}))
}

fn tasks(socket: &std::path::Path, args: &Args) -> Result<(), ClientError> {
    use delulu_proto::api::AssistantParams;
    use std::io::Read;
    let request = match (args.command.as_str(), args.rest.as_slice()) {
        ("stop-all", []) => serde_json::json!({"op":"stop_all"}),
        ("tasks", []) => serde_json::json!({"op":"list"}),
        ("pointer", rest) => pointer(rest).map_err(ClientError::Protocol)?,
        ("tasks", [arg]) => {
            let mut input = String::new();
            if arg == "@stdin" {
                std::io::stdin()
                    .take(1024 * 1024)
                    .read_to_string(&mut input)?;
            } else {
                input = arg.clone()
            }
            serde_json::from_str(&input).map_err(|e| ClientError::Protocol(e.to_string()))?
        }
        _ => {
            return Err(ClientError::Protocol(
                "Expected tasks [JSON|@stdin] or stop-all".into(),
            ))
        }
    };
    let mut client = Client::connect(socket, "assistant-cli")?;
    if args.command == "pointer" {
        client.set_timeout(Some(std::time::Duration::from_secs(110)))?;
    }
    let result = client.call(AssistantParams { request })?;
    if args.command == "stop-all" {
        println!("Stop requested.");
    } else {
        println!("{}", result.response);
    }
    Ok(())
}
