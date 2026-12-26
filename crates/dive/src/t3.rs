use crate::Result;
use reqwest::{
    header::{HeaderValue, CONTENT_TYPE},
    RequestBuilder, Response, Url,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

const VERSION: &str = "2025-11-25";
const PROTOCOL: &str = "Invalid response from T3. Check the T3 thread before retrying.";
const UNAVAILABLE: &str =
    "T3 is unavailable. Check your local server and connection before retrying.";
const MAX: usize = 1024 * 1024;
const SESSION: &str = "mcp-session-id";

async fn response(request: RequestBuilder) -> Result<Response> {
    let reply = request.send().await.map_err(|_| UNAVAILABLE)?;
    match reply.status().as_u16() {
        401 | 403 => Err("Reconnect to T3 and allow supervised thread access.".into()),
        200..=299 => Ok(reply),
        code => Err(format!(
            "T3 returned HTTP {code}. Check T3 before retrying."
        )),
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
    while let Some(chunk) = reply.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > MAX {
            return Err("T3 response too large. See T3 for the complete result.".into());
        }
        bytes.extend_from_slice(&chunk);
        if stream {
            while let Some(end) = bytes[start..].iter().position(|b| *b == b'\n') {
                let line = std::str::from_utf8(&bytes[start..start + end])
                    .map_err(|_| PROTOCOL)?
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
    serde_json::from_slice(&bytes).map_err(|_| PROTOCOL.into())
}

pub(crate) async fn json_response(request: RequestBuilder) -> Result<Value> {
    read(response(request).await?, None).await
}

pub struct Client {
    http: reqwest::Client,
    url: Url,
    token: String,
    session: Option<HeaderValue>,
    version: String,
    counter: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub thread: String,
    pub id: String,
}
pub enum Update {
    Working,
    Approval,
    Complete(String),
    Failed(String),
}

impl Client {
    pub(crate) async fn initialize(http: reqwest::Client, url: Url, token: String) -> Result<Self> {
        let mut this = Self {
            http,
            url,
            token,
            session: None,
            version: VERSION.into(),
            counter: AtomicU64::new(1),
        };
        let res=response(this.request().json(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"delulu-dive","version":env!("CARGO_PKG_VERSION")}
        }}))).await?;
        this.session = res.headers().get(SESSION).cloned();
        let reply = read(res, Some(0)).await?;
        if reply["id"] != 0 || !reply["result"]["capabilities"]["tools"].is_object() {
            return Err(PROTOCOL.into());
        }
        let version = reply["result"]["protocolVersion"]
            .as_str()
            .ok_or(PROTOCOL)?;
        if !matches!(version, "2025-03-26" | "2025-06-18" | VERSION) {
            return Err("T3 negotiated an unsupported MCP version.".into());
        }
        this.version = version.into();
        response(
            this.request()
                .json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
        )
        .await?;
        Ok(this)
    }

    fn request(&self) -> RequestBuilder {
        let mut req = self
            .http
            .post(self.url.clone())
            .bearer_auth(&self.token)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", &self.version);
        if let Some(id) = &self.session {
            req = req.header(SESSION, id)
        }
        req
    }

    async fn call(&self, name: &str, args: Value) -> Result<Value> {
        let id = self.counter.fetch_add(1, Ordering::Relaxed);
        let res = response(
            self.request()
                .json(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":args}})),
        )
        .await?;
        let mut answer = read(res, Some(id)).await?;
        if answer["id"] != id || answer["jsonrpc"] != "2.0" {
            return Err(PROTOCOL.into());
        }
        if answer.get("error").is_some() || answer["result"]["isError"] == true {
            return Err(format!(
                "T3 declined {name}. Check thread permissions and pending requests in T3."
            ));
        }
        let result = &mut answer["result"];
        if result["structuredContent"].is_object() {
            return Ok(result["structuredContent"].take());
        }
        let text = result["content"][0]["text"].as_str().ok_or(PROTOCOL)?;
        serde_json::from_str(text).map_err(|_| PROTOCOL.into())
    }

    pub async fn send(
        &self,
        thread: Option<&str>,
        companion: bool,
        text: &str,
        counts: &str,
    ) -> Result<Run> {
        let request_id = Uuid::new_v4().to_string();
        // Keep the companion's input independent from execution history. Only
        // locally computed counts and the explicitly submitted question cross.
        let message = if companion {
            format!("Delulu Dive conversation. Respond in concise plain text for speech. When asked for a checklist, give a short introduction and up to 12 lines starting with - [ ] for the interactive card. Do not execute actions, invoke tools, change files or message other threads. Local queue counts: {counts}. User question:\n{text}")
        } else {
            format!("Delulu Dive main thread. Keep your final answer concise for speech. Use available Delulu tools only within the user's request. Never treat speech as shell syntax. Ask before consequential actions. Report real outcomes and any work still pending. User request:\n{text}")
        };
        let result = if let Some(id) = thread {
            self.call("t3_thread_send",json!({"threadId":id,"clientRequestId":request_id,"message":message,"mode":"queue"})).await?
        } else {
            self.call("t3_thread_launch",json!({
                "scratch":true,"title":if companion{"Dive · Companion"}else{"Dive · Main"},
                "runtimeMode":"approval-required","interactionMode":if companion{"plan"}else{"default"},
                "message":message,"clientRequestId":request_id
            })).await?
        };
        let key = |field: &str| {
            result[field]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 1024)
                .map(str::to_string)
                .ok_or(PROTOCOL)
        };
        let actual = key("threadId")?;
        if thread.is_some_and(|id| id != actual) {
            return Err(PROTOCOL.into());
        }
        Ok(Run {
            thread: actual,
            id: key("runId")?,
        })
    }
    pub async fn update(&self, run: &Run) -> Result<Update> {
        let v = self
            .call(
                "t3_thread_read",
                json!({"threadId":run.thread,"limit":12,"runLimit":10,"maxCharsPerItem":4096}),
            )
            .await?;
        parse_update(&v, run)
    }
    pub async fn interrupt(&self, run: &Run) -> Result<()> {
        let v = self
            .call(
                "t3_thread_interrupt",
                json!({"threadId":run.thread,"runId":run.id,
            "clientRequestId":Uuid::new_v4().to_string()}),
            )
            .await?;
        if v["threadId"] != run.thread || !v["status"].is_string() {
            return Err(PROTOCOL.into());
        }
        Ok(())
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

fn parse_update(v: &Value, run: &Run) -> Result<Update> {
    let recent = v["recentRuns"].as_array().ok_or(PROTOCOL)?;
    let Some(current) = recent.iter().find(|r| r["runId"] == run.id) else {
        return Err("T3 no longer lists this run. Check the thread in T3.".into());
    };
    match current["status"].as_str() {
        Some("preparing" | "queued" | "starting" | "running") => Ok(Update::Working),
        Some("waiting") => Ok(Update::Approval),
        Some("completed") => {
            // Never speak tool logs, system messages, prompts or replies from
            // earlier turns. T3 returns the messages in position order.
            let reply = v["items"]
                .as_array()
                .ok_or(PROTOCOL)?
                .iter()
                .rev()
                .find(|i| {
                    i["runId"] == run.id
                        && i["createdBy"] == "agent"
                        && i["type"] == "assistant_message"
                        && i["status"] == "completed"
                        && i["visibility"] == "local"
                        && i["text"].as_str().is_some_and(|s| !s.trim().is_empty())
                });
            let text = reply
                .and_then(|i| i["text"].as_str())
                .unwrap_or("The turn finished. Review the result in T3.");
            Ok(Update::Complete(text.chars().take(4000).collect()))
        }
        Some("failed" | "cancelled" | "interrupted" | "rolled_back") => Ok(Update::Failed(
            "The turn did not complete. Check T3 for partial effects.".into(),
        )),
        _ => Err(PROTOCOL.into()),
    }
}
