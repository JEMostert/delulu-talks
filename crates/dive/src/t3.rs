use reqwest::{
    header::{HeaderValue, CONTENT_TYPE},
    RequestBuilder, Response, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

/// The newest stateful revision T3 accepts. It answers 400 to any other value
/// in the version header, including the later 2025-11-25.
const VERSION: &str = "2025-06-18";
const MAX: usize = 1024 * 1024;
const SESSION: &str = "mcp-session-id";

#[derive(Debug, PartialEq)]
pub enum Fault {
    /// The saved approval is gone. Only the user can grant a new one.
    Auth,
    /// No server, or a restarted one that lost this session. Safe to reopen.
    Offline,
    Protocol,
    Declined(String),
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auth => "T3 Code no longer accepts this connection. Connect again in Dive.",
            Self::Offline => "T3 Code isn't running. Open it and try again.",
            Self::Protocol => "T3 Code sent an unexpected answer.",
            Self::Declined(why) => why,
        })
    }
}
impl From<Fault> for String {
    fn from(fault: Fault) -> Self {
        fault.to_string()
    }
}
type Result<T> = std::result::Result<T, Fault>;

async fn response(request: RequestBuilder) -> Result<Response> {
    let reply = request.send().await.map_err(|_| Fault::Offline)?;
    match reply.status().as_u16() {
        401 | 403 => Err(Fault::Auth),
        404 | 502..=504 => Err(Fault::Offline),
        200..=299 => Ok(reply),
        code => Err(Fault::Declined(format!("T3 Code returned HTTP {code}."))),
    }
}

async fn read(mut reply: Response, id: Option<u64>) -> Result<Value> {
    let stream = reply
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.starts_with("text/event-stream"));
    let mut bytes = Vec::new();
    let mut start = 0;
    let mut event = String::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| Fault::Offline)? {
        if bytes.len() + chunk.len() > MAX {
            return Err(Fault::Declined(
                "That answer is too large to show here.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
        if stream {
            while let Some(end) = bytes[start..].iter().position(|b| *b == b'\n') {
                let line = std::str::from_utf8(&bytes[start..start + end])
                    .map_err(|_| Fault::Protocol)?
                    .trim_end_matches('\r');
                start += end + 1;
                if line.is_empty() {
                    if let Ok(value) = serde_json::from_str::<Value>(&event) {
                        if id.is_some() && value["id"].as_u64() == id {
                            return Ok(value);
                        }
                    }
                    event.clear();
                } else if let Some(data) = line.strip_prefix("data:") {
                    event.push_str(data.trim_start());
                    event.push('\n');
                }
            }
        }
    }
    serde_json::from_slice(&bytes).map_err(|_| Fault::Protocol)
}

pub(crate) async fn json_response(request: RequestBuilder) -> Result<Value> {
    read(response(request).await?, None).await
}

pub struct Client {
    http: reqwest::Client,
    url: Url,
    token: String,
    session: Mutex<Session>,
    counter: AtomicU64,
}

#[derive(Clone)]
struct Session {
    id: Option<HeaderValue>,
    version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub thread: String,
    pub id: String,
}
#[derive(Debug, PartialEq)]
pub enum Update {
    Working,
    /// T3 is waiting for a permission or an answer from the user.
    Approval,
    Complete,
    /// It never started: T3 handed this message to the turn before it.
    Merged,
    Failed(String),
}
/// What a thread shows about one run.
#[derive(Debug)]
pub struct Progress {
    pub update: Update,
    /// Everything the agent wrote in it so far, in order.
    pub said: Vec<Said>,
    /// Every unfinished run in the thread, oldest first.
    pub active: Vec<Run>,
}
/// One finished message from the agent.
#[derive(Debug, PartialEq)]
pub struct Said {
    pub id: String,
    pub text: String,
}

/// One provider instance, model and its options, as T3 names them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub instance: String,
    pub model: String,
    #[serde(default)]
    pub options: Map<String, Value>,
}
impl Choice {
    fn selection(&self) -> Value {
        json!({"instanceId":self.instance,"model":self.model,"options":self.options})
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub models: Vec<Model>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Model {
    pub id: String,
    pub label: String,
    /// How hard the model thinks, when T3 offers that choice.
    pub effort: Option<Effort>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Effort {
    pub id: String,
    pub values: Vec<String>,
    pub default: Option<String>,
}

/// How a new thread starts.
pub struct Launch<'a> {
    pub title: &'a str,
    pub choice: &'a Choice,
    pub message: &'a str,
}

impl Client {
    pub(crate) async fn initialize(http: reqwest::Client, url: Url, token: String) -> Result<Self> {
        let this = Self {
            http,
            url,
            token,
            session: Mutex::new(Session {
                id: None,
                version: VERSION.into(),
            }),
            counter: AtomicU64::new(1),
        };
        this.open().await?;
        Ok(this)
    }

    /// Start an MCP session. T3 forgets its sessions when it restarts, while
    /// the approval itself stays valid.
    async fn open(&self) -> Result<()> {
        let mut next = Session {
            id: None,
            version: VERSION.into(),
        };
        let res=response(self.request(&next).json(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"delulu-dive","version":env!("CARGO_PKG_VERSION")}
        }}))).await?;
        next.id = res.headers().get(SESSION).cloned();
        let reply = read(res, Some(0)).await?;
        if reply["id"] != 0 || !reply["result"]["capabilities"]["tools"].is_object() {
            return Err(Fault::Protocol);
        }
        next.version = reply["result"]["protocolVersion"]
            .as_str()
            .filter(|v| matches!(*v, "2025-03-26" | VERSION | "2025-11-25"))
            .ok_or(Fault::Protocol)?
            .into();
        response(
            self.request(&next)
                .json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
        )
        .await?;
        *self.session.lock().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    pub fn token(&self) -> &str {
        &self.token
    }
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    fn request(&self, session: &Session) -> RequestBuilder {
        let mut req = self
            .http
            .post(self.url.clone())
            .bearer_auth(&self.token)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", &session.version);
        if let Some(id) = &session.id {
            req = req.header(SESSION, id)
        }
        req
    }

    /// Every call is safe to repeat. Reads change nothing and each write
    /// carries a request ID, so T3 never starts the same work twice.
    async fn call(&self, name: &str, args: Value) -> Result<Value> {
        match self.attempt(name, &args).await {
            Err(Fault::Offline) => {
                self.open().await?;
                self.attempt(name, &args).await
            }
            result => result,
        }
    }

    async fn attempt(&self, name: &str, args: &Value) -> Result<Value> {
        let id = self.counter.fetch_add(1, Ordering::Relaxed);
        let session = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let res = response(
            self.request(&session)
                .json(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":args}})),
        )
        .await?;
        let mut answer = read(res, Some(id)).await?;
        if answer["id"] != id || answer["jsonrpc"] != "2.0" {
            return Err(Fault::Protocol);
        }
        if answer.get("error").is_some() || answer["result"]["isError"] == true {
            let why = answer["error"]["message"]
                .as_str()
                .or(answer["result"]["content"][0]["text"].as_str())
                .unwrap_or("No reason given.");
            let why: String = why.chars().take(240).collect();
            return Err(Fault::Declined(format!("T3 Code declined: {why}")));
        }
        let result = &mut answer["result"];
        if result["structuredContent"].is_object() {
            return Ok(result["structuredContent"].take());
        }
        let text = result["content"][0]["text"]
            .as_str()
            .ok_or(Fault::Protocol)?;
        serde_json::from_str(text).map_err(|_| Fault::Protocol)
    }

    /// Providers the user has set up in T3, in T3's order, and whether threads
    /// may run without asking for approval.
    pub async fn catalog(&self) -> Result<(Vec<Provider>, bool)> {
        let v = self.call("orchestrator_capabilities", json!({})).await?;
        Ok((providers(&v), v["runtimeMode"] == "full-access"))
    }

    /// `request` identifies this message. Repeating it after a lost reply
    /// returns the first result instead of starting the work twice.
    pub async fn launch(&self, launch: Launch<'_>, request: &str) -> Result<(Run, String)> {
        let v = self
            .call(
                "t3_thread_launch",
                json!({
                    "scratch":true,"title":launch.title,"runtimeMode":"full-access",
                    "interactionMode":"default","modelSelection":launch.choice.selection(),
                    "message":launch.message,"clientRequestId":request
                }),
            )
            .await?;
        Ok((run(&v)?, v["link"].as_str().unwrap_or_default().into()))
    }
    /// Starts a turn, or hands the message to the one in progress. T3 queues it
    /// as its own turn when the provider cannot take it halfway.
    pub async fn send(&self, thread: &str, message: &str, request: &str) -> Result<Run> {
        let v = self
            .call(
                "t3_thread_send",
                json!({"threadId":thread,"message":message,"mode":"auto","clientRequestId":request}),
            )
            .await?;
        run(&v)
            .ok()
            .filter(|r| r.thread == thread)
            .ok_or(Fault::Protocol)
    }
    /// Returns as soon as the run ends, or its state after about a second.
    pub async fn wait(&self, run: &Run) -> Result<Progress> {
        self.call(
            "t3_thread_wait",
            json!({"threadId":run.thread,"runId":run.id,"timeoutMs":1200}),
        )
        .await?;
        // T3 reports a run that waits for a permission as running. Only the
        // thread itself says that a request is pending, so always read it.
        let v = self
            .call(
                "t3_thread_read",
                json!({"threadId":run.thread,"limit":40,"runLimit":20,"maxCharsPerItem":6000}),
            )
            .await?;
        parse_update(&v, run)
    }
    pub async fn interrupt(&self, run: &Run) -> Result<()> {
        self.call(
            "t3_thread_interrupt",
            json!({"threadId":run.thread,"runId":run.id,
            "clientRequestId":uuid::Uuid::new_v4().to_string()}),
        )
        .await
        .map(drop)
    }
    /// Take back a message that waits for the current turn. False once it left
    /// T3's queue, because then only an interrupt can stop it.
    pub async fn withdraw(&self, run: &Run) -> Result<bool> {
        match self
            .call(
                "t3_queue",
                json!({"action":"cancel","threadId":run.thread,"queuedRunId":run.id}),
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(Fault::Declined(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }
    pub async fn revoke(&self) {
        let Some(url) = self.url.join("/oauth/mcp/revoke").ok() else {
            return;
        };
        let mut body = Url::parse("http://127.0.0.1").unwrap();
        body.query_pairs_mut().append_pair("token", &self.token);
        let _ = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body.query().unwrap().to_string())
            .send()
            .await;
    }
}

fn run(v: &Value) -> Result<Run> {
    let key = |field: &str| {
        v[field]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .map(str::to_string)
            .ok_or(Fault::Protocol)
    };
    Ok(Run {
        thread: key("threadId")?,
        id: key("runId")?,
    })
}

fn providers(v: &Value) -> Vec<Provider> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().map(str::to_string);
    list(&v["providers"])
        .iter()
        // T3 lists disabled instances too, with a reason in `constraints`.
        .filter(|p| list(&p["constraints"]).is_empty())
        .filter_map(|p| {
            let models: Vec<_> = list(&p["models"])
                .iter()
                .filter_map(|m| {
                    let id = text(&m["id"])?;
                    let effort = list(&m["options"]).iter().find_map(|o| {
                        let id = o["id"].as_str().filter(|id| {
                            matches!(*id, "effort" | "reasoningEffort" | "thought_level")
                        })?;
                        Some(Effort {
                            id: id.into(),
                            values: list(&o["values"]).iter().filter_map(text).collect(),
                            default: text(&o["default"]),
                        })
                    });
                    Some(Model {
                        label: text(&m["label"]).unwrap_or_else(|| label(&id)),
                        id,
                        effort,
                    })
                })
                .collect();
            let id = text(&p["providerInstanceId"])?;
            (!models.is_empty()).then(|| Provider {
                name: text(&p["displayName"]).unwrap_or_else(|| id.clone()),
                id,
                models,
            })
        })
        .collect()
}

/// Format an identifier when T3 supplies no label.
fn label(id: &str) -> String {
    let mut out = String::new();
    for part in id.split('-') {
        let digits = part.starts_with(|c: char| c.is_ascii_digit());
        if !out.is_empty() {
            out.push(if digits { '-' } else { ' ' });
        }
        if part == "gpt" {
            out.push_str("GPT");
        } else {
            let mut chars = part.chars();
            out.extend(chars.next().map(|c| c.to_ascii_uppercase()));
            out.push_str(chars.as_str());
        }
    }
    out
}

fn parse_update(v: &Value, run: &Run) -> Result<Progress> {
    let recent = v["recentRuns"].as_array().ok_or(Fault::Protocol)?;
    let active = recent
        .iter()
        .rev()
        .filter(|r| {
            matches!(
                r["status"].as_str(),
                Some("waiting" | "preparing" | "queued" | "starting" | "running")
            )
        })
        .filter_map(|r| {
            Some(Run {
                thread: run.thread.clone(),
                id: r["runId"].as_str()?.into(),
            })
        })
        .collect();
    // Never show tool logs, system messages, prompts or replies from other
    // turns. T3 returns the messages in position order.
    let said: Vec<_> = v["items"]
        .as_array()
        .ok_or(Fault::Protocol)?
        .iter()
        .filter(|i| {
            i["runId"] == run.id
                && i["createdBy"] == "agent"
                && i["type"] == "assistant_message"
                && i["status"] == "completed"
                && i["visibility"] == "local"
        })
        .filter_map(|i| {
            let text = i["text"].as_str().filter(|s| !s.trim().is_empty())?;
            let id = i["itemId"].as_str().filter(|s| !s.is_empty())?;
            Some(Said {
                id: id.into(),
                text: text.into(),
            })
        })
        .collect();
    let Some(current) = recent.iter().find(|r| r["runId"] == run.id) else {
        return Ok(Progress {
            update: Update::Failed("T3 Code no longer lists this work.".into()),
            said,
            active,
        });
    };
    let update = match current["status"].as_str() {
        Some("waiting") => Update::Approval,
        Some("preparing" | "queued" | "starting" | "running") => {
            if v["thread"]["pendingRequestCount"].as_u64() > Some(0) {
                Update::Approval
            } else {
                Update::Working
            }
        }
        Some("completed") if said.is_empty() => {
            Update::Failed("I couldn't read the result. Check T3 before retrying.".into())
        }
        Some("completed") => Update::Complete,
        Some("cancelled") if !current["startedAt"].is_string() => Update::Merged,
        Some("failed" | "cancelled" | "interrupted" | "rolled_back") => Update::Failed(
            "The work stopped before it finished. Some of it may already be done.".into(),
        ),
        _ => return Err(Fault::Protocol),
    };
    Ok(Progress {
        update,
        said,
        active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_usable_models_with_their_thinking_levels() {
        let list = providers(&json!({"providers":[
            {"providerInstanceId":"codex","displayName":"Codex","constraints":[],"models":[
                {"id":"sample-2-fast","options":[{"id":"serviceTier","values":["default"]},
                    {"id":"reasoningEffort","values":["low","high"],"default":"low"}]}]},
            {"providerInstanceId":"off","constraints":["Provider instance is disabled."],"models":[{"id":"x"}]},
            {"providerInstanceId":"empty","constraints":[],"models":[]}]}));
        assert_eq!(list.len(), 1);
        let model = &list[0].models[0];
        assert_eq!(model.label, "Sample-2 Fast");
        assert_eq!(model.effort.as_ref().unwrap().id, "reasoningEffort");
    }

    #[test]
    fn a_pending_permission_is_not_mistaken_for_progress() {
        let run = Run {
            thread: "t".into(),
            id: "r".into(),
        };
        let mut v = json!({"thread":{"pendingRequestCount":0},"recentRuns":[{"runId":"r","status":"running"}],"items":[]});
        assert_eq!(parse_update(&v, &run).unwrap().update, Update::Working);
        v["thread"]["pendingRequestCount"] = json!(1);
        assert_eq!(parse_update(&v, &run).unwrap().update, Update::Approval);
    }

    #[test]
    fn a_message_t3_merged_into_the_running_turn_is_not_a_failure() {
        let run = |id: &str| Run {
            thread: "t".into(),
            id: id.into(),
        };
        let mut v = json!({"recentRuns":[
            {"runId":"c","status":"queued","startedAt":null},
            {"runId":"b","status":"cancelled","startedAt":null},
            {"runId":"a","status":"running","startedAt":"now"}],"items":[]});
        let progress = parse_update(&v, &run("b")).unwrap();
        assert_eq!(progress.update, Update::Merged);
        assert_eq!(progress.active, [run("a"), run("c")]);
        v["recentRuns"][1]["startedAt"] = json!("now");
        assert!(matches!(
            parse_update(&v, &run("b")).unwrap().update,
            Update::Failed(_)
        ));
    }
}
