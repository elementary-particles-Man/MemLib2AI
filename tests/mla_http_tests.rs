use memlib2ai_core::mla::{AuthContext, PermissionClass};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn request(port: u16, method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n",
        method, path
    )
    .unwrap();
    if let Some(t) = token {
        write!(stream, "Authorization: Bearer {}\r\n", t).unwrap();
    }
    write!(
        stream,
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.map(|b| b.len()).unwrap_or(0)
    )
    .unwrap();
    if let Some(b) = body {
        write!(stream, "{}", b).unwrap();
    }
    stream.flush().unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

fn body_of(response: &str) -> String {
    response.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default()
}

fn header_value(response: &str, name: &str) -> Option<String> {
    let headers = response.split_once("\r\n\r\n").map(|(h, _)| h).unwrap_or("");
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(name) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn start_server(port: u16, root: std::path::PathBuf) {
    let bind = format!("127.0.0.1:{}", port);
    thread::spawn(move || {
        let auth = AuthContext {
            subject: "test-client".into(),
            permissions: vec![PermissionClass::Read, PermissionClass::Register],
            allowed_scopes: vec!["*".into()],
        };
        memlib2ai_core::mla::http::serve_http(root, &bind, "test-token".into(), auth).unwrap();
    });

    let mut connected = false;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(connected, "server did not start");
}

#[test]
fn http_mcp_and_oauth_full_flow() {
    let dir = std::env::temp_dir().join(format!("mla_http_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let port = free_port();
    start_server(port, dir.clone());

    // TC-08: health
    let resp = request(port, "GET", "/health", None, None);
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["status"], "ok");

    // TC-08: unauthenticated POST /mcp
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()),
        None,
    );
    assert!(resp.contains("401"));

    // TC-08: wrong bearer token
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()),
        Some("wrong"),
    );
    assert!(resp.contains("401"));

    // TC-08: initialize (default negotiates 2026-07-28 and returns resultType: complete)
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}).to_string()),
        Some("test-token"),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert!(body["result"]["serverInfo"]["name"].as_str().unwrap().contains("MLA"));
    assert_eq!(body["result"]["resultType"], "complete");
    assert_eq!(body["result"]["protocolVersion"], "2026-07-28");

    // TC-08: initialize backward compatibility for 2025-11-25
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":11,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}).to_string()),
        Some("test-token"),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["result"]["protocolVersion"], "2025-11-25");

    // TC-08: openapi.json exposes all 11 MLA tool paths with real inputSchema
    let resp = request(port, "GET", "/openapi.json", None, None);
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["paths"].as_object().unwrap().len(), 11);
    let inspect_schema = &body["paths"]["/mla/inspect"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert!(inspect_schema["properties"]["source_sha256"].is_object());
    assert!(body["paths"]["/mla/search"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]["sha"].is_object());
    assert_eq!(body["paths"]["/mla/inspect"]["post"]["security"][0]["bearerAuth"], json!([]));
    let verify_schema = &body["paths"]["/mla/verify"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(verify_schema["properties"]["expected_generation"]["type"], json!(["string", "integer"]));

    // TC-08: tools/list
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string()),
        Some("test-token"),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["result"]["tools"].as_array().unwrap().len(), 11);

    // TC-08: tools/call mla_register
    let args = json!({"source_name": "fixture.md", "content_utf8": "# fixture\nhello mla"});
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mla_register","arguments":args}})
                .to_string(),
        ),
        Some("test-token"),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert!(body["result"]["structuredContent"].is_object());

    // TC-08: unknown method
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":4,"method":"nope"}).to_string()),
        Some("test-token"),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"]["code"], -32601);

    // TC-08: oauth metadata
    let resp = request(port, "GET", "/.well-known/oauth-authorization-server", None, None);
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert!(body["token_endpoint"].is_string());

    let resp = request(port, "GET", "/.well-known/oauth-protected-resource", None, None);
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert!(body["authorization_servers"].is_array());

    // TC-09: OAuth step 1 - register client
    let resp = request(
        port,
        "POST",
        "/oauth/register",
        Some(&json!({"client_name": "test", "redirect_uris": ["http://127.0.0.1/cb"]}).to_string()),
        None,
    );
    assert!(resp.contains("201 Created"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    let client_id = body["client_id"].as_str().unwrap().to_string();
    assert!(!client_id.is_empty());

    // TC-09: OAuth step 2 - authorize with registered client_id and redirect_uri
    let auth_path = format!(
        "/oauth/authorize?client_id={}&redirect_uri=http://127.0.0.1/cb&state=xyz",
        client_id
    );
    let resp = request(port, "GET", &auth_path, None, None);
    assert!(resp.contains("302 Found"));
    let location = header_value(&resp, "Location").unwrap();
    assert!(location.contains("code="));
    assert!(location.contains("state=xyz"));
    let code = location
        .split("code=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .unwrap()
        .to_string();

    // TC-09: OAuth step 3 - exchange code for token + refresh_token
    let resp = request(
        port,
        "POST",
        "/oauth/token",
        Some(&json!({"code": code, "client_id": client_id, "redirect_uri": "http://127.0.0.1/cb"}).to_string()),
        None,
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    let access_token = body["access_token"].as_str().unwrap().to_string();
    let refresh_token = body["refresh_token"].as_str().unwrap().to_string();
    assert!(!refresh_token.is_empty());
    assert_eq!(body["token_type"], "Bearer");

    // TC-09: OAuth step 4 - access /mcp with issued access_token
    let resp = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":5,"method":"tools/list"}).to_string()),
        Some(&access_token),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["result"]["tools"].as_array().unwrap().len(), 11);

    // TC-10: OAuth error - empty redirect_uris on register
    let resp = request(
        port,
        "POST",
        "/oauth/register",
        Some(&json!({"client_name": "bad", "redirect_uris": []}).to_string()),
        None,
    );
    assert!(resp.contains("400 Bad Request"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"], "invalid_redirect_uri");

    // TC-10: OAuth error - missing client_id/redirect_uri
    let resp = request(port, "GET", "/oauth/authorize", None, None);
    assert!(resp.contains("400 Bad Request"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"], "invalid_request");

    // TC-10: OAuth error - unregistered redirect_uri rejected (open redirect protection)
    let bad_auth_path = format!(
        "/oauth/authorize?client_id={}&redirect_uri=https://evil.example/cb",
        client_id
    );
    let resp = request(port, "GET", &bad_auth_path, None, None);
    assert!(resp.contains("400 Bad Request"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"], "invalid_client");

    // TC-10: OAuth error - invalid grant code
    let resp = request(
        port,
        "POST",
        "/oauth/token",
        Some(&json!({"code": "bad-code"}).to_string()),
        None,
    );
    assert!(resp.contains("400 Bad Request"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"], "invalid_grant");

    // Persistence across server restart: new server instance on same root accepts existing token & client_id
    let port2 = free_port();
    start_server(port2, dir.clone());
    let resp = request(
        port2,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":6,"method":"tools/list"}).to_string()),
        Some(&access_token),
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["result"]["tools"].as_array().unwrap().len(), 11);

    let resp = request(
        port2,
        "GET",
        &format!("/oauth/authorize?client_id={}&redirect_uri=http://127.0.0.1/cb&state=s2", client_id),
        None,
        None,
    );
    assert!(resp.contains("302 Found"));

    // refresh_token works across restart and issues a usable access_token
    let resp = request(
        port2,
        "POST",
        "/oauth/token",
        Some(&json!({"grant_type": "refresh_token", "refresh_token": refresh_token, "client_id": client_id}).to_string()),
        None,
    );
    assert!(resp.contains("200 OK"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    let refreshed_token = body["access_token"].as_str().unwrap().to_string();
    let resp = request(
        port2,
        "POST",
        "/mcp",
        Some(&json!({"jsonrpc":"2.0","id":7,"method":"tools/list"}).to_string()),
        Some(&refreshed_token),
    );
    assert!(resp.contains("200 OK"));

    // invalid refresh_token is rejected
    let resp = request(
        port2,
        "POST",
        "/oauth/token",
        Some(&json!({"grant_type": "refresh_token", "refresh_token": "bad-rtok", "client_id": client_id}).to_string()),
        None,
    );
    assert!(resp.contains("400 Bad Request"));
    let body: serde_json::Value = serde_json::from_str(&body_of(&resp)).unwrap();
    assert_eq!(body["error"], "invalid_grant");

    let _ = std::fs::remove_dir_all(&dir);
}
