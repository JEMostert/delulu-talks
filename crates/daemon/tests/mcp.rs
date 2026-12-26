//! Exercise the real stdio process without touching the user's socket or display.
use delulu_daemon::client::Client;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

fn command(dir: &Path, name: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_delulud"));
    cmd.env_clear()
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .arg(name)
        .arg("--socket")
        .arg(dir.join("run/daemon.sock"));
    cmd
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Host {
    server: Process,
    replies: BufReader<ChildStdout>,
}

impl Host {
    fn new(dir: &Path, args: &[&str]) -> Self {
        let mut server = command(dir, "mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            replies: BufReader::new(server.stdout.take().unwrap()),
            server: Process(server),
        }
    }

    fn send(&mut self, line: impl std::fmt::Display) {
        writeln!(self.server.0.stdin.as_mut().unwrap(), "{line}").unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.replies.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        reply
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":"req","method":method,"params":params}));
        let reply = self.receive();
        assert_eq!(reply["id"], "req");
        reply
    }
    fn initialize(&mut self) {
        let reply = self.request("initialize", json!({
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"tester","version":"1"}
        }));
        assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");
        assert!(reply["result"]["capabilities"]["tools"].is_object());
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    }
    fn call(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name":name,"arguments":args}));
        assert!(r.get("error").is_none(), "{r}");
        r["result"].clone()
    }
    fn success(&mut self, name: &str, args: Value) -> Value {
        let result = self.call(name, args);
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(
            result["content"][0]["text"],
            result["structuredContent"].to_string()
        );
        result["structuredContent"].clone()
    }
}

#[test]
fn discovery_and_default_privacy_need_no_running_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::new(dir.path(), &[]);
    h.send("bad json");
    assert_eq!(h.receive()["error"]["code"], -32700);
    assert_eq!(h.request("tools/list", json!({}))["error"]["code"], -32600);
    let meta = json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}});
    assert_eq!(
        h.request("server/discover", meta.clone())["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    assert_eq!(
        h.request("tools/list", meta)["result"]["resultType"],
        "complete"
    );
    let unsupported = json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"other"}});
    assert_eq!(
        h.request("tools/list", unsupported)["error"]["code"],
        -32022
    );
    h.initialize();
    assert_eq!(h.request("ping", json!({}))["result"], json!({}));
    let catalog = h.request("tools/list", json!({}));
    assert_eq!(catalog["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.success("delulu_status", json!({})),
        json!({"connected":false,"tools":["delulu_status"],"input":false})
    );
    for name in [
        "delulu_windows",
        "delulu_capture",
        "delulu_tasks",
        "delulu_result",
        "delulu_submit",
        "delulu_stop_all",
        "delulu_tests",
        "delulu_gesture",
        "assistant.call",
    ] {
        assert_eq!(
            h.request("tools/call", json!({"name":name}))["error"]["code"],
            -32602
        );
    }
    drop(h.server.0.stdin.take());
    assert!(h.server.0.wait().unwrap().success());
}

#[test]
fn ipc_is_shared_but_tasks_and_cancellation_are_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let _daemon = Process(command(dir, "daemon").spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    while Client::connect(&dir.join("run/daemon.sock"), "test").is_err() {
        assert!(Instant::now() < deadline, "private daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let cli = command(dir, "tasks")
        .arg(r#"{"op":"submit","job":{"kind":"editor","text":"private"}}"#)
        .output()
        .unwrap();
    assert!(cli.status.success(), "{cli:?}");
    let other = serde_json::from_slice::<Value>(&cli.stdout).unwrap()["submitted"][0].clone();
    assert!(other.is_string());

    let mut h = Host::new(dir, &["--submit"]);
    h.initialize();
    assert_eq!(h.success("delulu_status", json!({}))["connected"], true);
    h.send(json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"delulu_submit","arguments":{"kind":"editor","text":"not a request"}}}));
    for bad in [
        json!({"kind":"tests","text":"true"}),
        json!({"kind":"draft","text":"ok","trusted":true}),
        json!({"command":"echo 1"}),
    ] {
        assert_eq!(h.call("delulu_submit", bad)["isError"], true);
    }
    assert_eq!(h.success("delulu_tasks", json!({})), json!({"tasks":[]}));
    for name in ["delulu_result", "delulu_cancel"] {
        assert_eq!(h.call(name, json!({"id":other}))["isError"], true);
    }
    let receipt = h.success("delulu_submit", json!({"kind":"editor","text":"requested"}));
    let own = &receipt["submitted"][0];
    assert!(own.is_string() && own != &other);
    assert_eq!(receipt, json!({"submitted":[own]}));
    let visible = h.success("delulu_tasks", json!({}));
    assert_eq!(visible["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(visible["tasks"][0]["id"], *own);
    assert!(h.success("delulu_result", json!({"id":own}))["detail"].is_string());
    assert_eq!(
        h.success("delulu_cancel", json!({"id":own})),
        json!({"cancelRequested":own})
    );

    let mut admin = Host::new(dir, &["--tasks", "--control"]);
    admin.initialize();
    let queue = admin.success("delulu_tasks", json!({}));
    assert_eq!(queue["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(queue["capacity"], 16);
    assert_eq!(queue["workers"], 2);
    assert!(queue.get("workflows").is_none());
    assert_eq!(
        admin.success("delulu_stop_all", json!({})),
        json!({"stopRequested":true})
    );
}

#[test]
fn grants_and_paths_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let root = d.join("allowed");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    std::fs::write(d.join("outside.wav"), "").unwrap();
    std::os::unix::fs::symlink(d.join("outside.wav"), root.join("link.wav")).unwrap();
    let p = root.to_str().unwrap();
    for flags in [
        &["--capture"][..],
        &["--trusted-project", p],
        &["--submit", "--audio-root", "/"],
        &["--shell"],
    ] {
        let out = command(d, "mcp").args(flags).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    let mut h = Host::new(d, &["--submit", "--audio-root", p, "--trusted-project", p]);
    h.initialize();
    for path in [root.join("link.wav"), root.join("../outside.wav")] {
        assert!(
            h.call("delulu_transcribe", json!({"audio":path}))["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("granted audio")
        );
    }
    assert_eq!(
        h.call("delulu_tests", json!({"project":p,"confirm":false}))["isError"],
        true
    );
    assert!(
        h.call("delulu_tests", json!({"project":d,"confirm":true}))["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("exact trusted project")
    );
}

#[test]
fn capture_requires_recent_selection_and_returns_only_the_matching_png() {
    // Reply at the daemon socket boundary. This checks transport and image
    // handling without requesting a real desktop preview.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("run")).unwrap();
    let listener = UnixListener::bind(dir.path().join("run/daemon.sock")).unwrap();
    let ipc = std::thread::spawn(move || {
        for (request, response) in [
            (
                json!({"op":"computer"}),
                json!({"windows":[{"token":"abc","title":"Test"}],"capture":true,"stopGeneration":42}),
            ),
            (
                json!({"op":"computer"}),
                json!({"windows":[{"token":"abc"}],"capture":true,"stopGeneration":42}),
            ),
            (
                json!({"op":"capture","token":"abc"}),
                json!({"token":"changed","png":"reject"}),
            ),
            (
                json!({"op":"computer","stopGeneration":42}),
                json!({"windows":[{"token":"abc"}],"capture":true,"stopGeneration":42}),
            ),
            (
                json!({"op":"capture","token":"abc"}),
                json!({"token":"abc","width":1,"height":1,"png":"iVBORw=="}),
            ),
            (
                json!({"op":"computer","stopGeneration":42}),
                json!({"windows":[],"stopGeneration":43}),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap()).lines();
            let mut read =
                || serde_json::from_str::<Value>(&reader.next().unwrap().unwrap()).unwrap();
            assert_eq!(read()["method"], "hello");
            writeln!(socket,"{}",json!({"id":1,"result":{"protocol":1,"daemonVersion":"test","mode":"normal","methods":["assistant.call"]}})).unwrap();
            assert_eq!(read()["params"]["request"], request);
            writeln!(socket, "{}", json!({"id":2,"result":{"response":response}})).unwrap();
        }
    });
    let mut titles = Host::new(dir.path(), &["--windows"]);
    titles.initialize();
    let list = titles.success("delulu_windows", json!({}));
    assert_eq!(list["windows"], json!([{"title":"Test"}]));
    assert_eq!(list["capture"], false);
    let mut h = Host::new(dir.path(), &["--windows", "--capture"]);
    h.initialize();
    let token = json!({"token":"abc"});
    assert_eq!(h.call("delulu_capture", token.clone())["isError"], true);
    h.success("delulu_windows", json!({}));
    assert_eq!(h.call("delulu_capture", token.clone())["isError"], true);
    assert_eq!(h.call("delulu_capture", token.clone())["isError"], true);
    h.success("delulu_windows", json!({}));
    let result = h.call("delulu_capture", token.clone());
    assert_eq!(
        result["structuredContent"],
        json!({"token":"abc","width":1,"height":1})
    );
    assert_eq!(
        result["content"][1],
        json!({"type":"image","mimeType":"image/png","data":"iVBORw=="})
    );
    assert_eq!(h.call("delulu_windows", json!({}))["isError"], true);
    assert_eq!(h.call("delulu_capture", token)["isError"], true);
    ipc.join().unwrap();
}

#[test]
fn desktop_navigation_needs_its_own_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mut observer = Host::new(dir.path(), &["--windows"]);
    observer.initialize();
    assert_eq!(
        observer.request(
            "tools/call",
            json!({"name":"delulu_navigate","arguments":{"action":"apps","target":"*"}})
        )["error"]["code"],
        -32602
    );
    let mut h = Host::new(dir.path(), &["--navigate"]);
    h.initialize();
    assert!(h.success("delulu_navigate", json!({"action":"apps","target":"*"}))["apps"].is_array());
    for action in ["click", "spawn", "type"] {
        assert_eq!(
            h.call("delulu_navigate", json!({"action":action,"target":"*"}))["isError"],
            true
        );
    }
}
