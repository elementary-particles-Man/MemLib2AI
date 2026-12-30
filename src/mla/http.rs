use crate::source::SourceStore;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use serde_json::{json, Value};

fn read_request(stream: &mut TcpStream, max_request_bytes: usize) -> std::io::Result<(String, String, Option<String>, Option<String>, Vec<u8>)> {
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
    let mut host_header = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_header = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("host") {
                host_header = Some(v.trim().to_string());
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
    Ok((method, path, auth_header, host_header, body))
}

fn send_response_with_headers(stream: &mut TcpStream, status: &str, extra_headers: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
        status,
        body.len(),
        extra_headers,
        body
    )?;
    stream.flush()?;
    Ok(())
}

fn send_response(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    send_response_with_headers(stream, status, "", body)
}

const ACCESS_TOKEN_TTL_SECS: u64 = 3600;
const REFRESH_TOKEN_TTL_SECS: u64 = 30 * 24 * 3600;

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct OAuthFileLock {
    #[cfg(unix)]
    file: std::fs::File,
}

impl OAuthFileLock {
    fn acquire(state_path: &std::path::Path) -> Option<Self> {
        let lock_path = state_path.with_extension("lock");
        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(lock_path)
            .ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            const LOCK_EX: i32 = 2;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            if unsafe { flock(file.as_raw_fd(), LOCK_EX) } != 0 {
                return None;
            }
            return Some(Self { file });
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Some(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for OAuthFileLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), LOCK_UN);
        }
    }
}

#[derive(Default)]
struct OAuthState {
    path: Option<std::path::PathBuf>,
    clients: std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>,
    codes: std::sync::Mutex<std::collections::HashMap<String, (String, String)>>,
    tokens: std::sync::Mutex<std::collections::HashSet<String>>,
    token_expires: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    refresh_tokens: std::sync::Mutex<std::collections::HashMap<String, String>>,
    refresh_expires: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    revoked_tokens: std::sync::Mutex<std::collections::HashSet<String>>,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct OAuthSnapshot {
    #[serde(default)]
    clients: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    tokens: std::collections::HashSet<String>,
    #[serde(default)]
    token_expires: std::collections::HashMap<String, u64>,
    #[serde(default)]
    refresh_tokens: std::collections::HashMap<String, String>,
    #[serde(default)]
    refresh_expires: std::collections::HashMap<String, u64>,
    #[serde(default)]
    revoked_tokens: std::collections::HashSet<String>,
}

impl OAuthState {
    fn load(store_root: &std::path::Path) -> Self {
        let path = store_root.join(".mla-oauth-state.json");
        let _guard = OAuthFileLock::acquire(&path);
        let snap: OAuthSnapshot = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            clients: std::sync::Mutex::new(snap.clients),
            codes: std::sync::Mutex::new(std::collections::HashMap::new()),
            tokens: std::sync::Mutex::new(snap.tokens),
            token_expires: std::sync::Mutex::new(snap.token_expires),
            refresh_tokens: std::sync::Mutex::new(snap.refresh_tokens),
            refresh_expires: std::sync::Mutex::new(snap.refresh_expires),
            revoked_tokens: std::sync::Mutex::new(snap.revoked_tokens),
        }
    }

    fn persist(&self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let Some(ref path) = self.path else { return };
        let _guard = OAuthFileLock::acquire(path);
        let clients = self.clients.lock().map(|c| c.clone()).unwrap_or_default();
        let tokens = self.tokens.lock().map(|t| t.clone()).unwrap_or_default();
        let token_expires = self.token_expires.lock().map(|t| t.clone()).unwrap_or_default();
        let refresh_tokens = self.refresh_tokens.lock().map(|r| r.clone()).unwrap_or_default();
        let refresh_expires = self.refresh_expires.lock().map(|r| r.clone()).unwrap_or_default();
        let revoked_tokens = self.revoked_tokens.lock().map(|r| r.clone()).unwrap_or_default();
        let Ok(data) = serde_json::to_string(&OAuthSnapshot {
            clients,
            tokens,
            token_expires,
            refresh_tokens,
            refresh_expires,
            revoked_tokens,
        }) else { return };
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), seq));
        let write_ok = std::fs::File::create(&tmp)
            .and_then(|mut f| {
                f.write_all(data.as_bytes())?;
                f.sync_all()
            })
            .is_ok();
        if write_ok {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn is_access_token_valid(&self, token: &str) -> bool {
        if self.revoked_tokens.lock().map(|r| r.contains(token)).unwrap_or(true) {
            return false;
        }
        let present = self.tokens.lock().map(|t| t.contains(token)).unwrap_or(false);
        if !present {
            return false;
        }
        let now = now_epoch_secs();
        match self.token_expires.lock().ok().and_then(|m| m.get(token).copied()) {
            Some(exp) => now < exp,
            // Legacy persisted tokens without expires_at remain valid for restart compatibility.
            None => true,
        }
    }
}

fn gen_id(prefix: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut rnd = [0u8; 32];
    let got_os_rand = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut rnd))
        .is_ok();
    let hex: String = if got_os_rand {
        rnd.iter().take(16).map(|b| format!("{:02x}", b)).collect()
    } else {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut h = Sha256::new();
        h.update(prefix.as_bytes());
        h.update(now.to_le_bytes());
        h.update(seq.to_le_bytes());
        h.update(std::process::id().to_le_bytes());
        h.finalize().iter().take(16).map(|b| format!("{:02x}", b)).collect()
    };
    format!("{}_{}", prefix, hex)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

struct ActiveConnGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v.replace("%3A", ":").replace("%2F", "/").replace("%3F", "?").replace("%3D", "=").replace("%26", "&"));
            }
        }
    }
    None
}

fn handle_client(
    mut stream: TcpStream,
    store_root: std::path::PathBuf,
    bearer_token: String,
    auth: super::AuthContext,
    extra_tokens: Vec<(String, super::AuthContext)>,
    max_request_bytes: usize,
    timeout_secs: u64,
    oauth: std::sync::Arc<OAuthState>,
) {
    let timeout = Some(std::time::Duration::from_secs(timeout_secs));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let (method, raw_path, auth_header, host_header, body_bytes) = match read_request(&mut stream, max_request_bytes) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
            let _ = send_response(&mut stream, "HTTP/1.1 413 Payload Too Large", r#"{"error":"payload too large"}"#);
            return;
        }
        Err(_) => return,
    };

    let (path, query) = raw_path.split_once('?').unwrap_or((&raw_path, ""));
    let origin = match host_header.as_deref() {
        Some(h) if h.starts_with("127.0.0.1") || h.starts_with("localhost") => format!("http://{}", h),
        Some(h) => format!("https://{}", h),
        None => "http://127.0.0.1:18130".to_string(),
    };

    if method == "GET" && path == "/openapi.json" {
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &openapi_document(&origin).to_string());
        return;
    }

    if method == "GET" && path == "/health" {
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", r#"{"status":"ok"}"#);
        return;
    }

    if method == "GET" && (path == "/.well-known/oauth-protected-resource" || path == "/.well-known/oauth-protected-resource/mcp") {
        let meta = json!({
            "resource": format!("{}/mcp", origin),
            "authorization_servers": [origin]
        });
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &meta.to_string());
        return;
    }

    if method == "GET" && path == "/.well-known/oauth-authorization-server" {
        let meta = json!({
            "issuer": origin,
            "authorization_endpoint": format!("{}/oauth/authorize", origin),
            "token_endpoint": format!("{}/oauth/token", origin),
            "registration_endpoint": format!("{}/oauth/register", origin),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256", "plain"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post"]
        });
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &meta.to_string());
        return;
    }

    if method == "POST" && path == "/oauth/register" {
        let req: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
        let redirect_uris: Vec<String> = req
            .get("redirect_uris")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| u.as_str().map(|s| s.to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if redirect_uris.is_empty() {
            let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", r#"{"error":"invalid_redirect_uri"}"#);
            return;
        }
        let client_id = gen_id("mla_client");
        if let Ok(mut clients) = oauth.clients.lock() {
            clients.insert(client_id.clone(), redirect_uris.clone());
        }
        oauth.persist();
        let resp = json!({
            "client_id": client_id,
            "client_name": req.get("client_name").cloned().unwrap_or_else(|| json!("MLA Remote MCP Client")),
            "redirect_uris": redirect_uris,
            "token_endpoint_auth_method": "none"
        });
        let _ = send_response(&mut stream, "HTTP/1.1 201 Created", &resp.to_string());
        return;
    }

    if method == "GET" && path == "/oauth/authorize" {
        let client_id = parse_query_param(query, "client_id").unwrap_or_default();
        let redirect_uri = parse_query_param(query, "redirect_uri").unwrap_or_default();
        let state = parse_query_param(query, "state").unwrap_or_default();
        if client_id.is_empty() || redirect_uri.is_empty() {
            let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", r#"{"error":"invalid_request"}"#);
            return;
        }
        let allowed = oauth
            .clients
            .lock()
            .ok()
            .and_then(|clients| clients.get(&client_id).map(|uris| uris.iter().any(|u| u == &redirect_uri)))
            .unwrap_or(false);
        if !allowed {
            let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", r#"{"error":"invalid_client"}"#);
            return;
        }
        let code = gen_id("mla_code");
        if let Ok(mut codes) = oauth.codes.lock() {
            codes.insert(code.clone(), (client_id, redirect_uri.clone()));
        }
        let sep = if redirect_uri.contains('?') { "&" } else { "?" };
        let loc = if state.is_empty() {
            format!("{}{}code={}", redirect_uri, sep, code)
        } else {
            format!("{}{}code={}&state={}", redirect_uri, sep, code, state)
        };
        let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", loc);
        let _ = stream.flush();
        return;
    }

    if method == "POST" && path == "/oauth/token" {
        let body_str = String::from_utf8_lossy(&body_bytes);
        let (grant_type, code, refresh_tok, req_client_id, req_redirect_uri) = if let Ok(v) = serde_json::from_slice::<Value>(&body_bytes) {
            (
                v.get("grant_type").and_then(|c| c.as_str()).unwrap_or("authorization_code").to_string(),
                v.get("code").and_then(|c| c.as_str()).unwrap_or("").to_string(),
                v.get("refresh_token").and_then(|c| c.as_str()).unwrap_or("").to_string(),
                v.get("client_id").and_then(|c| c.as_str()).map(|s| s.to_string()),
                v.get("redirect_uri").and_then(|c| c.as_str()).map(|s| s.to_string()),
            )
        } else {
            (
                parse_query_param(&body_str, "grant_type").unwrap_or_else(|| "authorization_code".to_string()),
                parse_query_param(&body_str, "code").unwrap_or_default(),
                parse_query_param(&body_str, "refresh_token").unwrap_or_default(),
                parse_query_param(&body_str, "client_id"),
                parse_query_param(&body_str, "redirect_uri"),
            )
        };
        let now = now_epoch_secs();
        let issued_client_id = if grant_type == "refresh_token" {
            let expired = oauth
                .refresh_expires
                .lock()
                .ok()
                .and_then(|m| m.get(&refresh_tok).copied())
                .is_some_and(|exp| now >= exp);
            let revoked = oauth
                .revoked_tokens
                .lock()
                .map(|r| r.contains(&refresh_tok))
                .unwrap_or(false);
            let stored_cid = if expired || revoked {
                None
            } else {
                oauth.refresh_tokens.lock().ok().and_then(|r| r.get(&refresh_tok).cloned())
            };
            match stored_cid {
                Some(cid) if req_client_id.as_deref().map(|c| c == cid).unwrap_or(true) => cid,
                _ => {
                    let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", r#"{"error":"invalid_grant"}"#);
                    return;
                }
            }
        } else {
            let entry = oauth.codes.lock().ok().and_then(|mut c| c.remove(&code));
            match entry {
                Some((cid, ruri))
                    if req_client_id.as_deref().map(|c| c == cid).unwrap_or(true)
                        && req_redirect_uri.as_deref().map(|r| r == ruri).unwrap_or(true) => cid,
                _ => {
                    let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", r#"{"error":"invalid_grant"}"#);
                    return;
                }
            }
        };
        let token = gen_id("mla_tok");
        let new_refresh = gen_id("mla_rtok");
        if grant_type == "refresh_token" && !refresh_tok.is_empty() {
            if let Ok(mut rtoks) = oauth.refresh_tokens.lock() {
                rtoks.remove(&refresh_tok);
            }
            if let Ok(mut rexp) = oauth.refresh_expires.lock() {
                rexp.remove(&refresh_tok);
            }
            if let Ok(mut rev) = oauth.revoked_tokens.lock() {
                rev.insert(refresh_tok.clone());
            }
        }
        if let Ok(mut toks) = oauth.tokens.lock() {
            toks.insert(token.clone());
        }
        if let Ok(mut texp) = oauth.token_expires.lock() {
            texp.insert(token.clone(), now + ACCESS_TOKEN_TTL_SECS);
        }
        if let Ok(mut rtoks) = oauth.refresh_tokens.lock() {
            rtoks.insert(new_refresh.clone(), issued_client_id);
        }
        if let Ok(mut rexp) = oauth.refresh_expires.lock() {
            rexp.insert(new_refresh.clone(), now + REFRESH_TOKEN_TTL_SECS);
        }
        oauth.persist();
        let resp = json!({
            "access_token": token,
            "refresh_token": new_refresh,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_TTL_SECS
        });
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &resp.to_string());
        return;
    }

    if method == "POST" && path == "/oauth/revoke" {
        let body_str = String::from_utf8_lossy(&body_bytes);
        let tok = if let Ok(v) = serde_json::from_slice::<Value>(&body_bytes) {
            v.get("token").and_then(|c| c.as_str()).unwrap_or("").to_string()
        } else {
            parse_query_param(&body_str, "token").unwrap_or_default()
        };
        if !tok.is_empty() {
            if let Ok(mut toks) = oauth.tokens.lock() {
                toks.remove(&tok);
            }
            if let Ok(mut texp) = oauth.token_expires.lock() {
                texp.remove(&tok);
            }
            if let Ok(mut rtoks) = oauth.refresh_tokens.lock() {
                rtoks.remove(&tok);
            }
            if let Ok(mut rexp) = oauth.refresh_expires.lock() {
                rexp.remove(&tok);
            }
            if let Ok(mut rev) = oauth.revoked_tokens.lock() {
                rev.insert(tok);
            }
            oauth.persist();
        }
        let _ = send_response(&mut stream, "HTTP/1.1 200 OK", r#"{"revoked":true}"#);
        return;
    }

    let resolved_auth = match auth_header.as_deref().and_then(|h| h.strip_prefix("Bearer ")) {
        Some(t) => {
            if constant_time_eq(t, &bearer_token) || oauth.is_access_token_valid(t) {
                Some(auth)
            } else {
                extra_tokens
                    .iter()
                    .find(|(tok, _)| constant_time_eq(t, tok))
                    .map(|(_, ctx)| ctx.clone())
            }
        }
        None => None,
    };

    let Some(auth) = resolved_auth else {
        let www_auth = format!("WWW-Authenticate: Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"\r\n", origin);
        let _ = send_response_with_headers(&mut stream, "HTTP/1.1 401 Unauthorized", &www_auth, r#"{"error":"unauthorized"}"#);
        return;
    };
    if method == "POST" && path.starts_with("/mla/") {
        let raw = path.trim_start_matches("/mla/").to_string();
        let tool = if raw.starts_with("mla_") { raw } else { format!("mla_{}", raw) };
        let req: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
        match super::dispatch_tool(&SourceStore::open(&store_root), &auth, &tool, req) {
            Ok(val) => {
                let _ = send_response(&mut stream, "HTTP/1.1 200 OK", &val.to_string());
            }
            Err(e) => {
                let _ = send_response(&mut stream, "HTTP/1.1 400 Bad Request", &json!({"error": e.to_string()}).to_string());
            }
        }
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
                let requested = params.get("protocolVersion").and_then(|v| v.as_str());
                let protocol_version = match requested {
                    Some("2025-11-25") => "2025-11-25",
                    _ => "2026-07-28",
                };
                let resp = json!({"jsonrpc":"2.0","id":req_id,"result":{"resultType":"complete","protocolVersion":protocol_version,"capabilities":{"tools":{}},"serverInfo":{"name":"MLA","version":super::MLA_API_VERSION}}});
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

fn openapi_path(path: &str, description: &str, schema: serde_json::Value) -> serde_json::Value {
    json!({
        "post": {
            "operationId": path.trim_start_matches('/'),
            "summary": description,
            "security": [{"bearerAuth": []}],
            "requestBody": {"required": true, "content": {"application/json": {"schema": schema}}},
            "responses": {"200": {"description": "MLA response"}}
        }
    })
}

fn openapi_document(origin: &str) -> serde_json::Value {
    let mut paths = serde_json::Map::new();
    for def in super::tool_definitions() {
        if let Some(name) = def.get("name").and_then(|v| v.as_str()) {
            let short = name.strip_prefix("mla_").unwrap_or(name);
            let desc = def.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let schema = def
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "additionalProperties": true}));
            paths.insert(format!("/mla/{}", short), openapi_path(short, desc, schema));
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": "MLA Memory API", "version": super::MLA_API_VERSION},
        "servers": [{"url": origin}],
        "paths": paths,
        "components": {"securitySchemes": {"bearerAuth": {"type": "http", "scheme": "bearer"}}}
    })
}

pub fn serve_http(store_root: std::path::PathBuf, bind_addr: &str, bearer_token: String, auth: super::AuthContext) -> std::io::Result<()> {
    serve_http_with_config(store_root, bind_addr, bearer_token, auth, &super::config::MlaConfig::default())
}

pub fn serve_http_with_config(
    store_root: std::path::PathBuf,
    bind_addr: &str,
    bearer_token: String,
    auth: super::AuthContext,
    cfg: &super::config::MlaConfig,
) -> std::io::Result<()> {
    serve_http_with_tokens(store_root, bind_addr, bearer_token, auth, Vec::new(), cfg)
}

pub fn serve_http_with_tokens(
    store_root: std::path::PathBuf,
    bind_addr: &str,
    bearer_token: String,
    auth: super::AuthContext,
    extra_tokens: Vec<(String, super::AuthContext)>,
    cfg: &super::config::MlaConfig,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(bind_addr)?;
    serve_http_with_listener(store_root, listener, bearer_token, auth, extra_tokens, cfg)
}

pub fn serve_http_with_listener(
    store_root: std::path::PathBuf,
    listener: TcpListener,
    bearer_token: String,
    auth: super::AuthContext,
    extra_tokens: Vec<(String, super::AuthContext)>,
    cfg: &super::config::MlaConfig,
) -> std::io::Result<()> {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    // CR4-01 / CR5-04: Run safe orphan `.mla-tmp/` and internal temp-file recovery at HTTP startup.
    let cleanup = super::register::cleanup_stale_mla_tmp_with_age(&store_root, 60);
    if !cleanup.errors.is_empty() {
        eprintln!(
            "mla startup tmp cleanup warnings: removed={} skipped_unsafe={} errors={:?}",
            cleanup.removed, cleanup.skipped_unsafe, cleanup.errors
        );
    }
    let _ = super::large_ingest::cleanup_stale_ingests(&store_root, 3600);
    let internal_cleanup = SourceStore::open(&store_root).recover_internal_tmp_files();
    if !internal_cleanup.errors.is_empty() || internal_cleanup.removed > 0 {
        eprintln!(
            "mla startup internal tmp recovery: removed={} skipped_unsafe={} errors={:?}",
            internal_cleanup.removed, internal_cleanup.skipped_unsafe, internal_cleanup.errors
        );
    }
    // P0: Start resident SemanticIndexWorker automatically with HTTP lifecycle.
    // Worker failures never block original registration, read, or verify.
    let dict = crate::semantic_tagger::load_dictionary_or_default(&store_root);
    let _semantic_worker = crate::semantic_tagger::SemanticIndexWorker::start(
        store_root.clone(),
        dict,
        "mla-http-worker-v1".to_string(),
        format!("http-worker-{}", std::process::id()),
        std::time::Duration::from_millis(200),
    );
    let active = Arc::new(AtomicUsize::new(0));
    let oauth = Arc::new(OAuthState::load(&store_root));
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
                let et = extra_tokens.clone();
                let oa = Arc::clone(&oauth);
                std::thread::spawn(move || {
                    let _guard = ActiveConnGuard(active_c);
                    handle_client(stream, sr, bt, ac, et, max_req, timeout_secs, oa);
                });
            }
            Err(_) => continue,
        }
    }
    Ok(())
}
