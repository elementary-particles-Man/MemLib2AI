use crate::source::SourceStore;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use serde_json::{json, Value};

fn read_request(stream: &mut TcpStream, max_request_bytes: usize) -> std::io::Result<(String, String, Option<String>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > 65536 {
            break;
        }
    }
    let header_text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = header_text.lines();
    let first = lines.next().unwrap_or("").to_string();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut content_len = 0usize;
    let mut auth_header = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_header = Some(v.trim().to_string());
            }
        }
    }
    if content_len > max_request_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "payload too large"));
    }
    let mut body = vec![0u8; content_len];
    if !body.is_empty() {
        stream.read_exact(&mut body)?;
    }
    Ok((method, path, auth_header, body))
}

fn send_response(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(stream, "{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, body.len(), body)?;
    stream.flush()?;
    Ok(())
}

fn handle_client(
    mut stream: TcpStream,
    store_root: std::path::PathBuf,
    bearer_token: String,
    auth: super::AuthContext,
    max_request_bytes: usize,
    timeout_secs: u64,
) {
    let timeout = Some(std::time::Duration::from_secs(timeout_secs));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let (method, path, auth_header, body_bytes) = match read_request(&mut stream, max_request_bytes) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
            let _ = send_response(&mut stream, "HTTP/1.1 413 Payload Too Large", r#"{"error":"payload too large"}"#);
            return;
        }
        Err(_) => return,
    };

    if method == "GET" && path == "/health" {
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", r#"{"status":"ok"}"#);
        return;
    }

    let expected = format!("Bearer {}", bearer_token);
    if auth_header.as_deref() != Some(expected.as_str()) {
        let _ = send_response(&mut stream, "HTTP/1.1 401 Unauthorized", r#"{"error":"unauthorized"}"#);
        return;
    }
    if method == "POST" && path == "/mcp" {
        let req: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));

        // Parse JSON-RPC request (simplified)
        let method_name = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let req_id = req.get("id").cloned().unwrap_or(Value::Null);
        let params = req.get("params").cloned().unwrap_or(json!({}));

        match method_name {
            "initialize" => {
                let resp = json!({"jsonrpc":"2.0","id":req_id,"result":{"resultType":"complete","protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"PIA","version":super::PIA_API_VERSION}}});
                let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
            }
            "ping" => {
                let resp = json!({"jsonrpc":"2.0","id":req_id,"result":{"resultType":"complete"}});
                let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
            }
            "tools/list" => {
                let resp = json!({"jsonrpc":"2.0","id":req_id,"result":{"resultType":"complete","tools": super::tool_definitions()}});
                let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
            }
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                match super::dispatch_tool(&SourceStore::open(&store_root), &auth, name, args) {
                    Ok(val) => {
                        let resp = json!({"jsonrpc":"2.0","id":req_id,"result":{"resultType":"complete","content":[{"type":"text","text":val.to_string()}],"structuredContent":val}});
                        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
                    }
                    Err(e) => {
                        let resp = json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32000,"message":e.to_string()}});
                        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
                    }
                }
            }
            _ => {
                let resp = json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32601,"message":"method not found"}});
                let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
            }
        }
    } else {
        let _ = send_response(&mut stream, "HTTP/1.1 404 Not Found", "{\"error\":\"not found\"}");
    }
}

pub fn serve_http(store_root: std::path::PathBuf, bind_addr: &str, bearer_token: String, auth: super::AuthContext) -> std::io::Result<()> {
    serve_http_with_config(store_root, bind_addr, bearer_token, auth, &super::config::PiaConfig::default())
}

pub fn serve_http_with_config(
    store_root: std::path::PathBuf,
    bind_addr: &str,
    bearer_token: String,
    auth: super::AuthContext,
    cfg: &super::config::PiaConfig,
) -> std::io::Result<()> {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let listener = TcpListener::bind(bind_addr)?;
    let active = Arc::new(AtomicUsize::new(0));
    let max_conns = cfg.max_concurrent_conns.max(1);
    let max_req = cfg.max_request_bytes;
    let timeout_secs = cfg.timeout_secs;
    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                if active.load(Ordering::SeqCst) >= max_conns {
                    let _ = send_response(&mut stream, "HTTP/1.1 503 Service Unavailable", r#"{"error":"too many connections"}"#);
                    continue;
                }
                let active_c = Arc::clone(&active);
                active_c.fetch_add(1, Ordering::SeqCst);
                let sr = store_root.clone();
                let bt = bearer_token.clone();
                let ac = auth.clone();
                std::thread::spawn(move || {
                    handle_client(stream, sr, bt, ac, max_req, timeout_secs);
                    active_c.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(_) => continue,
        }
    }
    Ok(())
}
