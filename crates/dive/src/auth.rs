use crate::{t3, Client, Fault, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{redirect::Policy, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use uuid::Uuid;

const INVALID: &str =
    "Use the local T3 MCP address on this computer. Relay and pairing links cannot be used here.";
const BAD_SERVER: &str = "T3 did not advertise a compatible local OAuth service.";
/// Dive never pauses for approvals, so a narrower grant cannot work.
pub const ACCESS: &str =
    "Dive needs Full access to work without approvals. Connect again and choose Full access.";
const DENIED: &str = "T3 authorization was declined or expired. Connect again.";

// Limit all OAuth, browser and RPC traffic to the same loopback authority.
// Do not forward credentials through a configured proxy, redirect or tunnel.
fn endpoint(s: &str) -> Result<Url> {
    let url = Url::parse(s.trim()).map_err(|_| INVALID)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/mcp"
        || url.port().is_none_or(|p| p == 0)
    {
        return Err(INVALID.into());
    }
    Ok(url)
}

/// Display only a validated endpoint during browser approval.
pub fn local_endpoint(input: &str) -> Result<String> {
    Ok(endpoint(input)?.to_string())
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 8192)
        .ok_or_else(|| BAD_SERVER.into())
}

fn callback(request: &str, state: &str, issuer: &str) -> Option<Result<String>> {
    let path = request
        .lines()
        .next()?
        .strip_prefix("GET ")?
        .split_whitespace()
        .next()?;
    if !path.starts_with("/callback?") {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let param = |name: &str| {
        let mut args = url.query_pairs().filter(|(k, _)| k == name);
        let value = args.next()?.1.into_owned();
        args.next().is_none().then_some(value)
    };
    if param("state")?.as_str() != state {
        return None;
    }
    Some(
        if param("iss").as_deref().is_some_and(|s| s != issuer) || param("error").is_some() {
            Err(DENIED.into())
        } else {
            param("code")
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DENIED.into())
        },
    )
}

/// The last page of the sign-in. Static text only, never a request value.
fn page(title: &str, text: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n<!doctype html><html lang=en><meta name=viewport content=\"width=device-width\">\
         <title>{title}</title><style>body{{min-height:100vh;margin:0;display:grid;place-content:center;\
         text-align:center;padding:24px;box-sizing:border-box;font:17px/1.5 system-ui,sans-serif;color:#eaf6ff;\
         background:linear-gradient(#0d3d5a,#081f3a 50%,#030e1a)}}h1{{font-weight:500;margin:0 0 8px}}\
         p{{margin:0;max-width:36ch;color:#b6d2e8}}</style><h1>{title}</h1><p>{text}</p>"
    )
}

async fn wait_redirect(listener: TcpListener, state: &str, issuer: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|_| DENIED)?;
        let mut bytes = Vec::new();
        let read = async {
            while bytes.len() < 16384 && !bytes.windows(4).any(|s| s == b"\r\n\r\n") {
                if stream.read_buf(&mut bytes).await? == 0 {
                    break;
                }
            }
            Ok::<_, std::io::Error>(())
        };
        if !matches!(timeout(Duration::from_secs(2), read).await, Ok(Ok(()))) {
            continue;
        }
        let result = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| callback(s, state, issuer));
        let answer = match &result {
            Some(Ok(_)) => page(
                "Back to Delulu",
                "T3 Code approved the connection. Return to Delulu to finish. You can close this tab.",
            ),
            Some(Err(_)) => page(
                "Not connected",
                "T3 Code did not approve the connection. Return to Delulu to try again.",
            ),
            None => "HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n".into(),
        };
        let _ = timeout(Duration::from_secs(1), stream.write_all(answer.as_bytes())).await;
        if let Some(result) = result {
            return result;
        }
    }
}

fn http() -> Result<reqwest::Client> {
    // Tauri updater enables reqwest's rustls-no-provider feature for the
    // whole binary. Its client builder also needs a provider for HTTP only.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| BAD_SERVER.into())
}

/// The address of the T3 server on this computer, from its own runtime file.
pub fn discover() -> Option<String> {
    Some(runtime()?.endpoint)
}

pub struct Runtime {
    pub endpoint: String,
    pub directory: PathBuf,
    pub pid: Option<u32>,
}

pub fn runtime() -> Option<Runtime> {
    let base = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".t3")))?;
    let bytes = std::fs::read(base.join("userdata/server-runtime.json")).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    // T3 leaves this file behind when it closes.
    #[cfg(target_os = "linux")]
    if let Some(pid) = v["pid"].as_u64() {
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            return None;
        }
    }
    Some(Runtime {
        endpoint: local_endpoint(&format!("{}/mcp", v["origin"].as_str()?)).ok()?,
        directory: base,
        pid: v["pid"].as_u64().and_then(|n| n.try_into().ok()),
    })
}

/// Reopen an approved connection. Never opens a browser.
pub async fn resume(input: &str, token: String) -> std::result::Result<Client, Fault> {
    let url = endpoint(input).map_err(Fault::Declined)?;
    let http = http().map_err(Fault::Declined)?;
    Client::initialize(http, url, token).await
}

/// Interactive authorization code flow with PKCE. The caller opens the
/// system browser only after validating both metadata documents.
pub async fn connect(input: &str, open: impl FnOnce(&str) -> Result<()>) -> Result<Client> {
    connect_with(input, |url| std::future::ready(open(&url))).await
}

/// Keep the caller's short-lived pairing resources alive only until the redirect.
pub async fn connect_with<G, F: std::future::Future<Output = Result<G>>>(
    input: &str,
    open: impl FnOnce(String) -> F,
) -> Result<Client> {
    let url = endpoint(input)?;
    let http = http()?;
    let issuer = url.origin().ascii_serialization();
    let resource =
        t3::json_response(http.get(format!("{issuer}/.well-known/oauth-protected-resource/mcp")))
            .await?;
    if resource["resource"] != url.as_str() || resource["authorization_servers"][0] != issuer {
        return Err(BAD_SERVER.into());
    }
    let meta =
        t3::json_response(http.get(format!("{issuer}/.well-known/oauth-authorization-server")))
            .await?;
    if meta["issuer"] != issuer
        || !meta["code_challenge_methods_supported"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "S256"))
    {
        return Err(BAD_SERVER.into());
    }
    let service = |k: &str, op: &str| -> Result<Url> {
        let target = format!("{issuer}/oauth/mcp/{op}");
        if meta[k] != target {
            return Err(BAD_SERVER.into());
        }
        Url::parse(&target).map_err(|_| BAD_SERVER.into())
    };
    let mut authorize = service("authorization_endpoint", "authorize")?;
    let token = service("token_endpoint", "token")?;
    let register = service("registration_endpoint", "register")?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "Cannot start the local approval listener.")?;
    let redirect = format!(
        "http://{}/callback",
        listener.local_addr().map_err(|_| DENIED)?
    );
    let registration = t3::json_response(http.post(register).json(&json!({
        "client_name":"Delulu","redirect_uris":[redirect],"grant_types":["authorization_code"],
        "response_types":["code"],"token_endpoint_auth_method":"none"
    })))
    .await?;
    let client = field(&registration, "client_id")?;
    let state = Uuid::new_v4().simple().to_string();
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let shared = [
        ("redirect_uri", redirect.as_str()),
        ("client_id", client),
        ("resource", url.as_str()),
    ];
    authorize
        .query_pairs_mut()
        .extend_pairs(shared)
        .extend_pairs([
            ("state", state.as_str()),
            ("response_type", "code"),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("scope", "orchestration:read orchestration:operate"),
        ]);
    let guard = open(authorize.into()).await?;
    let code = timeout(
        Duration::from_secs(300),
        wait_redirect(listener, &state, &issuer),
    )
    .await
    .map_err(|_| DENIED)??;
    drop(guard);
    let body = Url::parse("http://127.0.0.1")
        .unwrap()
        .query_pairs_mut()
        .extend_pairs(shared)
        .extend_pairs([
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
        ])
        .finish()
        .query()
        .unwrap()
        .to_string();
    let credentials = t3::json_response(
        http.post(token)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body),
    )
    .await?;
    let client =
        Client::initialize(http, url, field(&credentials, "access_token")?.to_owned()).await?;
    if !can_operate(&credentials) {
        client.revoke().await;
        return Err(ACCESS.into());
    }
    Ok(client)
}

fn can_operate(credentials: &Value) -> bool {
    // OAuth permits omission only when the granted scope matches the request.
    credentials.get("scope").is_none_or(|v| {
        v.as_str().is_some_and(|s| {
            ["orchestration:read", "orchestration:operate"]
                .iter()
                .all(|scope| s.split_ascii_whitespace().any(|grant| grant == *scope))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_or_malformed_grants_are_rejected() {
        for scope in [
            json!("orchestration:read"),
            json!("orchestration:read orchestration:operate-other"),
            json!(null),
        ] {
            assert!(!can_operate(&json!({"scope": scope})));
        }
        assert!(can_operate(
            &json!({"scope": "orchestration:operate orchestration:read"})
        ));
    }
    #[test]
    fn no_remote_server_or_credentials() {
        for u in [
            "http://localhost:3456/mcp",
            "http://127.0.0.1:8268/mcp",
            "http://[::1]:8080/mcp",
        ] {
            assert!(endpoint(u).is_ok())
        }
        for u in [
            "http://other:8080/mcp",
            "http://localhost.other:8080/mcp",
            "http://localhost:1234/mcp?token=1",
            "http://me@localhost:1234/mcp",
            "http://localhost:1234/other",
            "file:///mcp",
        ] {
            assert!(endpoint(u).is_err())
        }
    }
    #[test]
    fn unsolicited_redirect_cannot_authorize() {
        assert_eq!(
            callback("GET /callback?code=x&state=a HTTP/1.1", "b", "local"),
            None
        );
        assert!(callback(
            "GET /callback?code=x&state=a&iss=other HTTP/1.1",
            "a",
            "local"
        )
        .unwrap()
        .is_err());
        assert_eq!(
            callback("GET /callback?state=a&code=ok HTTP/1.1", "a", "local"),
            Some(Ok("ok".into()))
        );
    }
}
