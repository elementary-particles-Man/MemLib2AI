use memlib2ai_core::mla::{AuthContext, PermissionClass};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use serde_json::json;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn request(port: u16, method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n", method, path).unwrap();
    if let Some(t) = token {
        write!(stream, "Authorization: Bearer {}\r\n", t).unwrap();
    }
    write!(stream, "Content-Length: {}\r\nConnection: close\r\n\r\n", body.map(|b| b.len()).unwrap_or(0)).unwrap();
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

#[test]
fn http_mcp_smoke_flow() {
    let dir = std::env::temp_dir().join(format!("mla_http_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let port = free_port();
    let bind = format!("127.0.0.1:{}", port);
    let root = dir.clone();
    let handle = thread::spawn(move || {
        let auth = AuthContext {
            subject: "test-client".into(),
            permissions: vec![PermissionClass::Read, PermissionClass::Register],
            allowed_scopes: vec!["*".into()],
        };
        memlib2ai_core::mla::http::serve_http(root, &bind, "test-token".into(), auth).unwrap();
    });

    // wait for listener
    let mut connected = false;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(connected, "server did not start");

    // health
    let resp = request(port, "GET", "/health", None, None);
    assert!(resp.contains("200 OK"));
    assert!(resp.contains("ok"));

    // unauthenticated
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()), None);
    assert!(resp.contains("401"));

    // wrong token
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()), Some("wrong"));
    assert!(resp.contains("401"));

    // initialize
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}).to_string()), Some("test-token"));
    assert!(resp.contains("MLA"));

    // tools/list
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string()), Some("test-token"));
    assert!(resp.contains("mla_register"));
    assert!(resp.contains("mla_search"));

    // register via tools/call
    let args = json!({"source_name": "fixture.md", "content_utf8": "# fixture\nhello mla"});
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mla_register","arguments":args}}).to_string()), Some("test-token"));
    assert!(resp.contains("structuredContent"));

    // unknown method
    let resp = request(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":4,"method":"nope"}).to_string()), Some("test-token"));
    assert!(resp.contains("-32601"));

    // oauth metadata
    let resp = request(port, "GET", "/.well-known/oauth-authorization-server", None, None);
    assert!(resp.contains("token_endpoint"));
    let resp = request(port, "GET", "/.well-known/oauth-protected-resource", None, None);
    assert!(resp.contains("authorization_servers"));

    let _ = std::fs::remove_dir_all(&dir);
}
