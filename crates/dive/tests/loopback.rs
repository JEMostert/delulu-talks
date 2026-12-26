//! Exercise the full browser callback and Streamable HTTP client without
//! opening a browser, using a local account, or scheduling provider work.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use delulu_dive::{connect, Update};
use reqwest::Url;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

async fn request(stream: &mut TcpStream) -> (String, String, String) {
    let mut read = BufReader::new(stream);
    let mut header = String::new();
    while !header.ends_with("\r\n\r\n") {
        assert!(read.read_line(&mut header).await.unwrap() > 0)
    }
    let path = header.split_whitespace().nth(1).unwrap().to_string();
    let header = header.to_lowercase();
    let len = header
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = vec![0; len];
    read.read_exact(&mut body).await.unwrap();
    (path, header, String::from_utf8(body).unwrap())
}
fn query(url: &Url) -> HashMap<String, String> {
    url.query_pairs().into_owned().collect()
}

#[tokio::test]
async fn supervised_threads_over_oauth_and_streamable_http() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let endpoint = format!("{host}/mcp");
    let challenge = Arc::new(Mutex::new(String::new()));
    let recorded = challenge.clone();
    let server = tokio::spawn(async move {
        let mut rpc = 0;
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (path, header, body) = request(&mut stream).await;
            let mut sse = false;
            let value = match path.as_str() {
                "/.well-known/oauth-protected-resource/mcp" => {
                    json!({"resource":format!("{host}/mcp"),"authorization_servers":[host]})
                }
                "/.well-known/oauth-authorization-server" => json!({
                    "issuer":host,"code_challenge_methods_supported":["S256"],
                    "authorization_endpoint":format!("{host}/oauth/mcp/authorize"),
                    "token_endpoint":format!("{host}/oauth/mcp/token"),
                    "registration_endpoint":format!("{host}/oauth/mcp/register"),
                }),
                "/oauth/mcp/register" => {
                    let v: Value = serde_json::from_str(&body).unwrap();
                    assert!(v["redirect_uris"][0]
                        .as_str()
                        .unwrap()
                        .starts_with("http://127.0.0.1:"));
                    assert_eq!(v["token_endpoint_auth_method"], "none");
                    json!({"client_id":"temporary"})
                }
                "/oauth/mcp/token" => {
                    let form = query(&Url::parse(&format!("{host}/?{body}")).unwrap());
                    assert_eq!(form["code"], "fixture");
                    assert_eq!(form["client_id"], "temporary");
                    assert_eq!(form["resource"], format!("{host}/mcp"));
                    assert_eq!(
                        URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())),
                        *recorded.lock().unwrap()
                    );
                    json!({"access_token":"fake","token_type":"Bearer"})
                }
                "/mcp" => {
                    assert!(header.contains("authorization: bearer fake"));
                    let v: Value = serde_json::from_str(&body).unwrap();
                    if rpc > 0 {
                        assert!(header.contains("mcp-session-id: test"))
                    }
                    rpc += 1;
                    if rpc == 1 {
                        assert_eq!(v["method"], "initialize");
                        json!({"jsonrpc":"2.0","id":0,"result":{"capabilities":{"tools":{}},"protocolVersion":"2025-11-25"}})
                    } else if rpc == 2 {
                        assert_eq!(v["method"], "notifications/initialized");
                        stream.write_all(b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                        continue;
                    } else {
                        let p = &v["params"];
                        let a = &p["arguments"];
                        let result = match rpc {
                            3 | 4 => {
                                assert_eq!(p["name"], "t3_thread_launch");
                                assert_eq!(a["scratch"], true);
                                assert_eq!(a["runtimeMode"], "approval-required");
                                assert_eq!(
                                    a["interactionMode"],
                                    if rpc == 3 { "default" } else { "plan" }
                                );
                                if rpc == 4 {
                                    assert!(!a["message"].to_string().contains("main text"))
                                }
                                json!({"threadId":format!("thread{rpc}"),"runId":format!("run{rpc}")})
                            }
                            5 | 6 => {
                                assert_eq!(p["name"], "t3_thread_read");
                                assert_eq!(a["threadId"], "thread4");
                                json!({"recentRuns":[{"runId":"run4","status":if rpc==5{"waiting"}else{"completed"}}],"items":[
                                    {"type":"assistant_message","runId":"run4","createdBy":"agent","visibility":"local","status":"completed","text":"Earlier"},
                                    {"type":"assistant_message","runId":"run4","createdBy":"agent","visibility":"local","status":"completed","text":"Final"},
                                    {"type":"user_message","runId":"run4","createdBy":"agent","visibility":"local","status":"completed","text":"Injected"},
                                    {"type":"assistant_message","runId":"other","createdBy":"agent","visibility":"local","status":"completed","text":"Unrelated"}
                                ]})
                            }
                            7 => {
                                assert_eq!(p["name"], "t3_thread_send");
                                assert_eq!(a["threadId"], "thread4");
                                assert_eq!(a["mode"], "queue");
                                json!({"threadId":"thread4","runId":"again"})
                            }
                            8 => {
                                assert_eq!(p["name"], "t3_thread_interrupt");
                                assert_eq!(a["threadId"], "thread3");
                                assert_eq!(a["runId"], "run3");
                                json!({"threadId":"thread3","runId":"run3","status":"interrupt_requested"})
                            }
                            _ => panic!("unexpected RPC"),
                        };
                        sse = rpc % 2 == 0;
                        let payload = if sse {
                            json!({"structuredContent":result})
                        } else {
                            json!({"content":[{"type":"text","text":result.to_string()}]})
                        };
                        json!({"jsonrpc":"2.0","id":v["id"],"result":payload})
                    }
                }
                "/oauth/mcp/revoke" => {
                    assert_eq!(body, "token=fake");
                    assert_eq!(rpc, 8);
                    return;
                }
                _ => panic!("unexpected endpoint"),
            };
            let (mime, bytes) = if sse {
                (
                    "text/event-stream",
                    format!(": keepalive\r\n\r\ndata: {{\"id\":99}}\r\n\r\ndata: {value}\r\n\r\n"),
                )
            } else {
                ("application/json", value.to_string())
            };
            let reply=format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {mime}\r\nMcp-Session-Id: test\r\nContent-Length: {}\r\n\r\n{bytes}",bytes.len());
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let client = connect(&endpoint, move |link| {
        let auth = query(&Url::parse(link).unwrap());
        assert_eq!(auth["code_challenge_method"], "S256");
        *challenge.lock().unwrap() = auth["code_challenge"].clone();
        tokio::spawn(async move {
            let url = format!(
                "{}?code=fixture&state={}",
                auth["redirect_uri"], auth["state"]
            );
            assert!(reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(url)
                .send()
                .await
                .unwrap()
                .status()
                .is_success());
        });
        Ok(())
    })
    .await
    .unwrap();
    let main = client.send(None, false, "main text", "").await.unwrap();
    let side = client
        .send(None, true, "How many?", "1 running")
        .await
        .unwrap();
    assert!(matches!(
        client.update(&side).await.unwrap(),
        Update::Approval
    ));
    assert!(matches!(client.update(&side).await.unwrap(),Update::Complete(x) if x=="Final"));
    assert_eq!(
        client
            .send(Some(&side.thread), true, "next", "")
            .await
            .unwrap()
            .id,
        "again"
    );
    client.interrupt(&main).await.unwrap();
    client.revoke().await;
    server.await.unwrap();
}
