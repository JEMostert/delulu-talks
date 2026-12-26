//! Stdio only. A host launches one process per session. The daemon remains
//! the single owner of the queue, resources, observations and stop generation.

mod tools;

use delulu_proto::framing::{Frame, LineDecoder};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use tools::Session;

const HELP: &str = "\
usage: delulud mcp [--socket PATH] [grants]

Speak MCP on stdin/stdout. Only delulu_status is exposed by default.
Run Delulu or delulud daemon under the same user for live operations.

  --windows              share live window metadata, including titles
  --capture              additionally share selected window images (requires --windows)
  --navigate             switch windows, launch apps and open T3 threads, web
                         addresses, files and folders on a Niri desktop
  --tasks                read all Assistant tasks and results
  --submit               submit drafts, editor handoffs and action items, read and
                         cancel this MCP process's own tasks
  --audio-root DIR       allow transcription of WAV files under DIR (requires --submit)
  --trusted-project DIR  allow Cargo tests in exactly DIR (requires --submit)
                         Combined with --audio-root, enables meeting reports.
  --control              allow stopping all Assistant work

Grants apply to the entire MCP process. Only trust projects whose code you
would execute yourself. Tool output can leave your computer via the MCP host.";

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub(super) fn serve(socket: Option<PathBuf>, args: &[String]) -> ExitCode {
    if matches!(args, [s] if s == "--help" || s == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let mut server = match Session::new(socket, args) {
        Ok(session) => Server {
            session,
            initialized: false,
        },
        Err(e) => {
            eprintln!("delulud mcp: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match server.run(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("delulud mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Server {
    session: Session,
    initialized: bool,
}

fn error(code: i32, message: &str) -> Value {
    json!({"code": code, "message": message})
}
fn failure(id: &Value, error: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":error})
}

impl Server {
    fn run(&mut self, mut input: impl Read, mut output: impl Write) -> io::Result<()> {
        let mut lines = LineDecoder::new(1024 * 1024);
        let mut buf = [0; 8192];
        loop {
            let count = input.read(&mut buf)?;
            if count == 0 {
                return Ok(());
            }
            for frame in lines.push(&buf[..count]) {
                let request = match frame {
                    Frame::Line(line) => serde_json::from_str(&line).ok(),
                    _ => None,
                };
                let response = match request {
                    Some(req) => self.respond(req),
                    None => Some(failure(
                        &Value::Null,
                        error(-32700, "Invalid JSON or frame over 1 MiB"),
                    )),
                };
                if let Some(response) = response {
                    serde_json::to_writer(&mut output, &response)?;
                    output.write_all(b"\n")?;
                    output.flush()?;
                }
            }
        }
    }

    fn respond(&mut self, req: Value) -> Option<Value> {
        if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
            return Some(failure(&Value::Null, error(-32600, "Invalid request")));
        }
        // Never dispatch a tool call disguised as a notification.
        let id = req.get("id")?;
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(failure(&Value::Null, error(-32600, "Invalid id")));
        }
        let params = &req["params"];
        if req.get("params").is_some() && !params.is_object() {
            return Some(failure(id, error(-32602, "Expected object parameters")));
        }
        let result = self.dispatch(req["method"].as_str().unwrap(), params);
        Some(match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(err) => failure(id, err),
        })
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, Value> {
        let info = json!({"name":"delulu", "version":env!("CARGO_PKG_VERSION")});
        if method == "initialize" {
            let requested = params["protocolVersion"]
                .as_str()
                .ok_or_else(|| error(-32602, "Missing protocolVersion"))?;
            let version = if LEGACY.contains(&requested) {
                requested
            } else {
                LEGACY[0]
            };
            self.initialized = true;
            return Ok(
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":info}),
            );
        }
        // Modern clients declare the version on each request. Earlier clients
        // negotiate it once with initialize and receive legacy response shapes.
        let meta = &params["_meta"];
        let modern = match meta.get("io.modelcontextprotocol/protocolVersion") {
            Some(v) if v == MODERN => true,
            Some(v) => {
                return Err(
                    json!({"code":-32022, "message":"Unsupported protocol version",
                "data":{"supported":[MODERN],"requested":v}}),
                )
            }
            None if method == "ping" => return Ok(json!({})),
            None if self.initialized => false,
            None => return Err(error(-32600, "Initialize MCP or supply protocol metadata")),
        };
        let mut result = match method {
            "server/discover" if modern => json!({
                "supportedVersions":[MODERN],"capabilities":{"tools":{}},
                "_meta":{"io.modelcontextprotocol/serverInfo":info}
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools":self.session.catalog()}),
            "tools/call" => self.session.call(params)?,
            _ => return Err(error(-32601, "Method not found")),
        };
        if modern {
            result["resultType"] = json!("complete");
        }
        Ok(result)
    }
}
