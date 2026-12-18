use pageindex2gpt_core::compression::{measure, CompressionConfig, CompressionStore};
use pageindex2gpt_core::resolution::{MemoryStore, ReadRequest, Resolution};
use pageindex2gpt_core::source::{sha256_hex, ByteRange, SourceStore};
use pageindex2gpt_core::{BitBuffer, BitOrder, BitRange};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Cli {
    command: String,
    values: HashMap<String, String>,
    flags: HashSet<String>,
}

impl Cli {
    fn parse() -> Result<Self, String> {
        let mut args = env::args().skip(1);
        let command = args.next().ok_or_else(usage)?;
        let mut cli = Self {
            command,
            ..Self::default()
        };
        while let Some(arg) = args.next() {
            let key = arg.strip_prefix("--").ok_or_else(usage)?.to_string();
            if let Some(value) = args.next() {
                if value.starts_with("--") {
                    cli.flags.insert(key);
                    let next_key = value.trim_start_matches('-').to_string();
                    cli.flags.insert(next_key);
                } else {
                    cli.values.insert(key, value);
                }
            } else {
                cli.flags.insert(key);
            }
        }
        Ok(cli)
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    fn required(&self, key: &str) -> Result<&str, String> {
        self.value(key)
            .ok_or_else(|| format!("missing --{key}\n{}", usage()))
    }
}

fn usage() -> String {
    "usage: pig <register|inspect|children|read|forget|compress|search|benchmark|experiment> [--source-sha SHA] [--root GPTMEM_ROOT]\n\
register: --input PATH; copy one immutable source and create catalog/source-map entries\n\
inspect: verify source identity, Source Map shape and one-pass parser anchors\n\
children: list structural children; --node-id selects a parent\n\
read: --resolution R0|R1|R2|R3|RAW; R2/R3 use --ordinal or --node-id; RAW needs --byte-start/--byte-end or --bit-start/--bit-end\n\
forget: tombstone one source and remove only its exact source, normalized view, and optional --artifact/--search-index files\n\
mcp-server: read-only JSON-RPC stdio server exposing pig_children and pig_read\n\
compress: build reference artifact; --artifact PATH, --frame-token-limit N, and --frame-byte-limit N are optional\n\
search: restart-safe exact bit search; --artifact PATH --needle-hex HEX [--needle-bit-len N]\n\
benchmark: compare raw zstd, fixed-byte-ID zstd, stage1 and stage1+zstd with range I/O; --timing-repetitions N is optional\n\
experiment: run bounded EX01/EX02/EX03/PIXEL Rust comparison paths; outputs measured and NOT_RUN boundaries".to_string()
}

fn root(cli: &Cli) -> PathBuf {
    cli.value("root")
        .map(PathBuf::from)
        .or_else(|| env::var_os("GPTMEM_ROOT").map(PathBuf::from))
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join("GPTMem")))
        .unwrap_or_else(|| PathBuf::from("GPTMem"))
}

fn resolution(value: &str) -> Result<Resolution, String> {
    match value.to_ascii_uppercase().as_str() {
        "R0" => Ok(Resolution::R0),
        "R1" => Ok(Resolution::R1),
        "R2" => Ok(Resolution::R2),
        "R3" => Ok(Resolution::R3),
        "RAW" => Ok(Resolution::Raw),
        _ => Err(format!("unknown resolution {value}")),
    }
}

fn number<T: std::str::FromStr>(cli: &Cli, key: &str) -> Result<Option<T>, String> {
    cli.value(key)
        .map(|value| {
            value
                .parse::<T>()
                .map_err(|_| format!("invalid --{key}: {value}"))
        })
        .transpose()
}

fn source_sha(cli: &Cli) -> Result<&str, String> {
    cli.required("source-sha")
}

fn register(cli: &Cli) -> Result<(), String> {
    let input = PathBuf::from(cli.required("input")?);
    let result = SourceStore::open(root(cli))
        .register_file(&input)
        .map_err(|error| error.to_string())?;
    print_json(&result)
}

fn forget(cli: &Cli) -> Result<(), String> {
    let hash = source_sha(cli)?;
    let mut derived = Vec::new();
    if let Some(path) = cli.value("artifact") {
        derived.push(PathBuf::from(path));
        if cli.value("search-index").is_none() {
            derived.push(PathBuf::from(format!("{path}.fmidx")));
        }
    }
    if let Some(path) = cli.value("search-index") {
        derived.push(PathBuf::from(path));
    }
    let result = SourceStore::open(root(cli))
        .forget_source(hash, &derived)
        .map_err(|error| error.to_string())?;
    print_json(&result)
}

fn compression_config(cli: &Cli) -> Result<CompressionConfig, String> {
    let mut config = CompressionConfig::default();
    if let Some(limit) = number::<usize>(cli, "frame-token-limit")? {
        if limit == 0 {
            return Err("--frame-token-limit must be non-zero".to_string());
        }
        config.frame_token_limit = limit;
    }
    if let Some(limit) = number::<usize>(cli, "frame-byte-limit")? {
        if limit == 0 {
            return Err("--frame-byte-limit must be non-zero".to_string());
        }
        config.frame_byte_limit = Some(limit);
    }
    if let Some(repetitions) = number::<usize>(cli, "timing-repetitions")? {
        if repetitions == 0 {
            return Err("--timing-repetitions must be non-zero".to_string());
        }
        config.range_timing_repetitions = repetitions;
    }
    if cli.flags.contains("no-direct-search-index") {
        config.build_direct_search_index = false;
    }
    Ok(config)
}

fn print_json<T: Serialize>(value: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|error| error.to_string())?
    );
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid output path: {}", path.display()))?;
    let temporary = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        fs::File::open(parent)
            .map_err(|error| error.to_string())?
            .sync_all()
            .map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn inspect(cli: &Cli) -> Result<(), String> {
    let hash = source_sha(cli)?;
    let store = MemoryStore::open(root(cli));
    let source = store.source(hash).map_err(|error| error.to_string())?;
    let identity = source.identity().map_err(|error| error.to_string())?;
    let verification = store
        .verify_parser_against_source_map(hash)
        .map_err(|error| error.to_string())?;
    let output = serde_json::json!({
        "status": if verification.verified { "PASS" } else { "FAIL" },
        "implementation": pageindex2gpt_core::IMPLEMENTATION_VERSION,
        "source": {
            "sha256": identity.sha256,
            "byte_len": identity.byte_len,
            "valid_bit_len": identity.valid_bit_len,
            "bit_order": format!("{:?}", identity.bit_order),
            "generation": identity.generation_id(),
            "path": source.path(),
        },
        "source_map": verification,
    });
    print_json(&output)
}

fn children(cli: &Cli) -> Result<(), String> {
    print_json(&children_value(cli)?)
}

fn children_value(cli: &Cli) -> Result<Value, String> {
    let hash = source_sha(cli)?;
    let store = MemoryStore::open(root(cli));
    let parent = cli.value("node-id");
    let all = store
        .children(hash, parent)
        .map_err(|error| error.to_string())?;
    let cursor = number::<usize>(cli, "cursor")?.unwrap_or(0);
    let limit = number::<usize>(cli, "limit")?.unwrap_or(all.len());
    let end = (cursor + limit).min(all.len());
    let next_cursor = (end < all.len()).then_some(end);
    Ok(json!({
        "status": "OK",
        "source_sha256": hash,
        "resolution": "R1",
        "cursor": cursor,
        "next_cursor": next_cursor,
        "children": &all[cursor.min(all.len())..end],
        "missing": [],
        "integrity": {"source_sha256": hash, "total_children": all.len(), "semantic_top_k": false}
    }))
}

fn read(cli: &Cli) -> Result<(), String> {
    print_json(&read_value(cli)?)
}

fn read_value(cli: &Cli) -> Result<Value, String> {
    let hash = source_sha(cli)?;
    let selected_resolution = resolution(cli.required("resolution")?)?;
    let mut request = ReadRequest::new(selected_resolution);
    request.node_id = cli.value("node-id").map(ToOwned::to_owned);
    request.ordinal = number(cli, "ordinal")?;
    request.budget_bytes = number(cli, "budget-bytes")?;
    request.cursor = number(cli, "cursor")?;
    if let (Some(start), Some(end)) = (number(cli, "byte-start")?, number(cli, "byte-end")?) {
        request.byte_range = Some(ByteRange::new(start, end).map_err(|error| error.to_string())?);
    }
    if let (Some(start), Some(end)) = (number(cli, "bit-start")?, number(cli, "bit-end")?) {
        request.bit_range = Some(BitRange::new(start, end).map_err(|error| error.to_string())?);
    }
    let store = MemoryStore::open(root(cli));
    let response = store
        .read(hash, request)
        .map_err(|error| error.to_string())?;
    serde_json::to_value(response).map_err(|error| error.to_string())
}

fn read_all_bits(
    cli: &Cli,
) -> Result<(String, BitBuffer, pageindex2gpt_core::SourceIdentity), String> {
    let hash = source_sha(cli)?.to_string();
    let store = MemoryStore::open(root(cli));
    let source = store.source(&hash).map_err(|error| error.to_string())?;
    let identity = source.identity().map_err(|error| error.to_string())?;
    let bits = source
        .read_bit_range(
            BitRange::new(0, identity.valid_bit_len).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    Ok((hash, bits, identity))
}

fn mcp_tool_schema() -> Value {
    json!({
        "tools": [
            {
                "name": "pig_children",
                "description": "Read structural children from the registered PIG source map. Read-only.",
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["source_sha256"],
                    "properties": {
                        "source_sha256": {"type": "string"},
                        "node_id": {"type": ["string", "null"]},
                        "cursor": {"type": "integer", "minimum": 0},
                        "limit": {"type": "integer", "minimum": 0}
                    }
                },
                "annotations": {"readOnlyHint": true}
            },
            {
                "name": "pig_read",
                "description": "Read an exact PIG resolution or source range. Read-only and receipt-bearing.",
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["source_sha256", "resolution"],
                    "properties": {
                        "source_sha256": {"type": "string"},
                        "resolution": {"type": "string", "enum": ["R0", "R1", "R2", "R3", "RAW"]},
                        "node_id": {"type": ["string", "null"]},
                        "ordinal": {"type": "integer", "minimum": 0},
                        "cursor": {"type": "integer", "minimum": 0},
                        "budget_bytes": {"type": "integer", "minimum": 0},
                        "byte_start": {"type": "integer", "minimum": 0},
                        "byte_end": {"type": "integer", "minimum": 0},
                        "bit_start": {"type": "integer", "minimum": 0},
                        "bit_end": {"type": "integer", "minimum": 0}
                    }
                },
                "annotations": {"readOnlyHint": true}
            }
        ]
    })
}

fn mcp_value_string(value: &Value, key: &str) -> Result<String, String> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(value) if value.as_u64().is_some() => Ok(value.to_string()),
        _ => Err(format!("mcp argument {key} must be a string or integer")),
    }
}

fn mcp_allowed_key(command: &str, key: &str) -> bool {
    match command {
        "children" => matches!(key, "source_sha256" | "node_id" | "cursor" | "limit"),
        "read" => matches!(
            key,
            "source_sha256"
                | "resolution"
                | "node_id"
                | "ordinal"
                | "cursor"
                | "budget_bytes"
                | "byte_start"
                | "byte_end"
                | "bit_start"
                | "bit_end"
        ),
        _ => false,
    }
}

fn mcp_cli(root_path: &Path, command: &str, arguments: &Value) -> Result<Cli, String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| "mcp tool arguments must be an object".to_string())?;
    if let Some(key) = object.keys().find(|key| !mcp_allowed_key(command, key)) {
        return Err(format!("unsupported mcp argument {key} for {command}"));
    }
    let mut values = HashMap::new();
    values.insert("root".to_string(), root_path.to_string_lossy().into_owned());
    for (key, value) in object {
        if value.is_null() {
            continue;
        }
        let cli_key = match key.as_str() {
            "source_sha256" => "source-sha".to_string(),
            "budget_bytes" => "budget-bytes".to_string(),
            "byte_start" => "byte-start".to_string(),
            "byte_end" => "byte-end".to_string(),
            "bit_start" => "bit-start".to_string(),
            "bit_end" => "bit-end".to_string(),
            _ => key.replace('_', "-"),
        };
        values.insert(cli_key, mcp_value_string(value, key)?);
    }
    Ok(Cli {
        command: command.to_string(),
        values,
        flags: HashSet::new(),
    })
}

fn mcp_receipt(cli: &Cli, tool_name: &str, result: &Value) -> Value {
    let source_sha = result
        .get("source_sha256")
        .and_then(Value::as_str)
        .unwrap_or("");
    let source_generation = if source_sha.is_empty() {
        None
    } else {
        MemoryStore::open(root(cli))
            .source(source_sha)
            .ok()
            .and_then(|source| source.identity().ok())
            .map(|identity| identity.generation_id())
    };
    let result_digest = serde_json::to_vec(result)
        .map(|bytes| sha256_hex(&bytes))
        .unwrap_or_else(|_| "serialization-error".to_string());
    json!({
        "tool": tool_name,
        "source_sha256": source_sha,
        "source_generation": source_generation,
        "integrity": result.get("integrity").cloned().unwrap_or(Value::Null),
        "result_sha256": result_digest
    })
}

fn mcp_call_tool(root_path: &Path, name: &str, arguments: &Value) -> Result<Value, String> {
    match name {
        "pig_children" => {
            let cli = mcp_cli(root_path, "children", arguments)?;
            let result = children_value(&cli)?;
            let receipt = mcp_receipt(&cli, name, &result);
            let mut result = result;
            result["receipt"] = receipt;
            Ok(result)
        }
        "pig_read" => {
            let cli = mcp_cli(root_path, "read", arguments)?;
            let result = read_value(&cli)?;
            let receipt = mcp_receipt(&cli, name, &result);
            let mut result = result;
            result["receipt"] = receipt;
            Ok(result)
        }
        _ => Err(format!("unknown PIG tool: {name}")),
    }
}

fn mcp_response(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn mcp_error(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}})
}

fn mcp_tool_result(id: &Value, cli: &Cli, name: &str, arguments: &Value) -> Value {
    match mcp_call_tool(&root(cli), name, arguments) {
        Ok(structured) => {
            let text = serde_json::to_string(&structured)
                .unwrap_or_else(|error| format!("{{\"status\":\"ERROR\",\"error\":{error:?}}}"));
            mcp_response(
                id,
                json!({
                    "content": [{"type": "text", "text": text}],
                    "structuredContent": structured,
                    "isError": false
                }),
            )
        }
        Err(error) => mcp_response(
            id,
            json!({
                "content": [{"type": "text", "text": error}],
                "structuredContent": {"status": "ERROR"},
                "isError": true
            }),
        ),
    }
}

fn resolve_mcp_root(cli: &Cli) -> Result<PathBuf, String> {
    if let Some(r) = cli.values.get("root") {
        return Ok(PathBuf::from(r));
    }
    if let Some(p) = cli.values.get("config") {
        let cfg = pageindex2gpt_core::pia::config::load(Path::new(p))?;
        return Ok(cfg.root);
    }
    if let Ok(p) = std::env::var("PIA_CONFIG") {
        let cfg = pageindex2gpt_core::pia::config::load(Path::new(&p))?;
        return Ok(cfg.root);
    }
    let default_cfg = Path::new("pia-config.json");
    if default_cfg.exists() {
        let cfg = pageindex2gpt_core::pia::config::load(default_cfg)?;
        return Ok(cfg.root);
    }
    Ok(root(cli))
}

fn mcp_server(cli: &Cli) -> Result<(), String> {
    let root_path = resolve_mcp_root(cli)?;
    let store = SourceStore::open(&root_path);
    let auth = pageindex2gpt_core::pia::AuthContext {
        subject: "stdio-client".to_string(),
        permissions: vec![
            pageindex2gpt_core::pia::PermissionClass::Read,
            pageindex2gpt_core::pia::PermissionClass::Register,
        ],
        allowed_scopes: vec!["*".to_string()],
    };
    let stdin = io::stdin();
    let mut stdout = io::BufWriter::new(io::stdout());
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = mcp_error(&Value::Null, -32700, error.to_string());
                serde_json::to_writer(&mut stdout, &response).map_err(|e| e.to_string())?;
                stdout.write_all(b"\n").map_err(|e| e.to_string())?;
                stdout.flush().map_err(|e| e.to_string())?;
                continue;
            }
        };
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            if let Some(id) = request.get("id") {
                let response = mcp_error(id, -32600, "method is required");
                serde_json::to_writer(&mut stdout, &response).map_err(|e| e.to_string())?;
                stdout.write_all(b"\n").map_err(|e| e.to_string())?;
                stdout.flush().map_err(|e| e.to_string())?;
            }
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let response = match method {
            "server/discover" => mcp_response(
                id,
                json!({
                    "resultType": "complete",
                    "supportedVersions": ["2026-07-28", "2025-11-25"],
                    "capabilities": {"tools": {}},
                    "ttlMs": 0,
                    "cacheScope": "private"
                }),
            ),
            "initialize" => mcp_response(
                id,
                json!({
                    "resultType": "complete",
                    "protocolVersion": "2025-11-25",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "pageindex2gpt-pig", "version": pageindex2gpt_core::IMPLEMENTATION_VERSION}
                }),
            ),
            "tools/list" => mcp_response(id, json!({ "resultType": "complete", "tools": pageindex2gpt_core::pia::tool_definitions() })),
            "tools/call" => {
                let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params.get("name").and_then(Value::as_str);
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match name {
                    Some(name) => match pageindex2gpt_core::pia::dispatch_tool(&store, &auth, name, arguments) {
                        Ok(result) => {
                            let text = serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
                            mcp_response(id, json!({
                                "resultType": "complete",
                                "content": [{"type": "text", "text": text}],
                                "structuredContent": result,
                                "isError": false
                            }))
                        }
                        Err(err) => mcp_response(id, json!({
                            "resultType": "complete",
                            "content": [{"type": "text", "text": err.to_string()}],
                            "isError": true
                        })),
                    },
                    None => mcp_error(id, -32602, "tools/call requires params.name"),
                }
            }
            "ping" => mcp_response(id, json!({"resultType": "complete"})),
            _ => mcp_error(id, -32601, format!("unsupported MCP method: {method}")),
        };
        serde_json::to_writer(&mut stdout, &response).map_err(|error| error.to_string())?;
        stdout.write_all(b"\n").map_err(|error| error.to_string())?;
        stdout.flush().map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn compress(cli: &Cli, benchmark: bool) -> Result<(), String> {
    let (hash, bits, identity) = read_all_bits(cli)?;
    let config = compression_config(cli)?;
    let store = CompressionStore::compress(identity.clone(), &bits, &config)
        .map_err(|error| error.to_string())?;
    let search_index_bytes = store
        .direct_search_index_sidecar_bytes()
        .map_err(|error| error.to_string())?;
    let restored = store.restore_all().map_err(|error| error.to_string())?;
    if cli.value("artifact").is_some() {
        let current_source = SourceStore::open(root(cli))
            .source(&hash)
            .map_err(|error| error.to_string())?;
        let current_identity = current_source
            .identity()
            .map_err(|error| error.to_string())?;
        if current_identity.sha256 != identity.sha256
            || current_identity.byte_len != identity.byte_len
            || current_identity.valid_bit_len != identity.valid_bit_len
            || current_identity.bit_order != identity.bit_order
            || current_identity.generation_id() != identity.generation_id()
        {
            return Err("source generation changed before artifact publication".to_string());
        }
    }
    let mut search_index_artifact = None;
    if let Some(path) = cli.value("artifact") {
        write_atomic(
            Path::new(path),
            &store.to_json_bytes().map_err(|error| error.to_string())?,
        )?;
        if !search_index_bytes.is_empty() {
            let sidecar = format!("{path}.fmidx");
            write_atomic(Path::new(&sidecar), &search_index_bytes)?;
            search_index_artifact = Some(sidecar);
        }
    }
    let stage2_total_bytes = serde_json::to_vec(&store.header)
        .map_err(|error| error.to_string())?
        .len() as u64
        + store
            .frames
            .iter()
            .map(|frame| frame.payload.len() as u64)
            .sum::<u64>()
        + store.position_index_bytes()
        + store.search_index_bytes();
    let output = serde_json::json!({
        "status": if restored.bits == bits { "PASS" } else { "FAIL" },
        "source_sha256": hash,
        "source_generation": store.source_identity.generation_id(),
        "representation_generation": store.representation_generation,
        "dictionary_generation": store.header.dictionary_generation,
        "code_table_generation": store.header.code_table_generation,
        "frames": store.frames.len(),
        "frame_token_limit": config.frame_token_limit,
        "frame_byte_limit": config.frame_byte_limit,
        "frame_input_bytes": store
            .frames
            .iter()
            .map(|frame| (frame.index.input_bit_end - frame.index.input_bit_start).div_ceil(8))
            .collect::<Vec<_>>(),
        "raw_bytes": bits.byte_len(),
        "valid_bits": bits.bit_len,
        "stage2_payload_bytes": store.frames.iter().map(|frame| frame.payload.len()).sum::<usize>(),
        "stage2_total_bytes": stage2_total_bytes,
        "stage2_codec": store.storage_codec(),
        "stage2_frame_encoded_bytes": store.stage1_encoded_bytes(),
        "position_index_bytes": store.position_index_bytes(),
        "search_index_bytes": store.search_index_bytes(),
        "persisted_direct_search_index_bytes": search_index_bytes.len(),
        "total_with_persisted_direct_search_index_bytes": stage2_total_bytes + search_index_bytes.len() as u64,
        "direct_search_index": {
            "mode": if store.fm_index.is_some() { "runtime-fm-index" } else { "disabled" },
            "memory_bytes": store.fm_index.as_ref().map_or(0, |index| index.memory_bytes())
        },
        "artifact": cli.value("artifact"),
        "search_index_artifact": search_index_artifact,
        "full_restore": {"byte_exact": restored.bits == bits, "sha256": sha256_hex(&restored.bits.to_bytes()), "frames_read": restored.frames_read, "physical_bytes_read": restored.physical_bytes_read}
    });
    if benchmark {
        return print_json(&output);
    }
    print_json(&output)
}

fn hex_bytes(value: &str) -> Result<Vec<u8>, String> {
    if !value.len().is_multiple_of(2) {
        return Err("--needle-hex must contain an even number of hex digits".to_string());
    }
    (0..value.len())
        .step_by(2)
        .map(|offset| {
            u8::from_str_radix(&value[offset..offset + 2], 16)
                .map_err(|_| format!("invalid hex at --needle-hex offset {offset}"))
        })
        .collect()
}

fn search(cli: &Cli) -> Result<(), String> {
    let artifact = PathBuf::from(cli.required("artifact")?);
    let artifact_bytes = fs::read(&artifact).map_err(|error| error.to_string())?;
    let expected_source_generation = if cli.value("root").is_some() {
        let artifact_store = CompressionStore::from_json_bytes(&artifact_bytes)
            .map_err(|error| error.to_string())?;
        let source = SourceStore::open(root(cli))
            .source(&artifact_store.source_identity.sha256)
            .map_err(|error| error.to_string())?;
        let source_identity = source.identity().map_err(|error| error.to_string())?;
        if source_identity.sha256 != artifact_store.source_identity.sha256
            || source_identity.byte_len != artifact_store.source_identity.byte_len
            || source_identity.valid_bit_len != artifact_store.source_identity.valid_bit_len
            || source_identity.bit_order != artifact_store.source_identity.bit_order
        {
            return Err("artifact/source identity mismatch".to_string());
        }
        Some(source_identity.generation_id())
    } else {
        None
    };
    let sidecar = cli
        .value("search-index")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{}.fmidx", artifact.display())));
    let sidecar_bytes = if sidecar.exists() {
        Some(fs::read(&sidecar).map_err(|error| error.to_string())?)
    } else {
        None
    };
    let store = if let Some(index_bytes) = sidecar_bytes.as_deref() {
        CompressionStore::from_json_bytes_with_search_index_bound(
            &artifact_bytes,
            index_bytes,
            expected_source_generation.as_deref(),
        )
        .map_err(|error| error.to_string())?
    } else {
        CompressionStore::from_json_bytes(&artifact_bytes).map_err(|error| error.to_string())?
    };
    let needle_bytes = hex_bytes(cli.required("needle-hex")?)?;
    let needle_bit_len = cli
        .value("needle-bit-len")
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| "invalid --needle-bit-len".to_string())
        })
        .transpose()?
        .unwrap_or((needle_bytes.len() * 8) as u64);
    let needle = BitBuffer::from_bytes(needle_bytes, needle_bit_len, BitOrder::Msb0)
        .map_err(|error| error.to_string())?;
    let result = store
        .search_bits(&needle)
        .map_err(|error| error.to_string())?;
    print_json(&json!({
        "status": "OK",
        "artifact": artifact,
        "search_index": sidecar,
        "restart_direct_search": result.search_mode == "fm-index",
        "result": result
    }))
}

fn benchmark(cli: &Cli) -> Result<(), String> {
    let (_hash, bits, identity) = read_all_bits(cli)?;
    let mut ranges = Vec::new();
    for byte_len in [512u64, 1024, 4096] {
        let bit_len = (byte_len * 8).min(bits.bit_len);
        ranges.push(BitRange::new(0, bit_len).map_err(|error| error.to_string())?);
        if bits.bit_len > bit_len * 2 {
            let middle = bits.bit_len / 2;
            ranges.push(
                BitRange::new(
                    middle.saturating_sub(bit_len / 2),
                    (middle + bit_len / 2).min(bits.bit_len),
                )
                .map_err(|error| error.to_string())?,
            );
            ranges.push(
                BitRange::new(bits.bit_len.saturating_sub(bit_len), bits.bit_len)
                    .map_err(|error| error.to_string())?,
            );
        }
    }
    let mut config = compression_config(cli)?;
    if cli.value("timing-repetitions").is_none() {
        config.range_timing_repetitions = 25;
    }
    let measurements =
        measure(identity, &bits, &config, &ranges).map_err(|error| error.to_string())?;
    print_json(&measurements)
}

fn experiment(cli: &Cli) -> Result<(), String> {
    let (hash, bits, identity) = read_all_bits(cli)?;
    let config = compression_config(cli)?;
    let report = pageindex2gpt_core::experiments::run(identity, &bits, &config)
        .map_err(|error| error.to_string())?;
    print_json(&serde_json::json!({
        "status": report.get("status").and_then(serde_json::Value::as_str).unwrap_or("UNKNOWN"),
        "source_sha256": hash,
        "experiment": report
    }))
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command.as_str() {
        "register" => register(&cli),
        "inspect" => inspect(&cli),
        "children" => children(&cli),
        "read" => read(&cli),
        "forget" => forget(&cli),
        "config-init" => {
            let cfg_path = std::path::PathBuf::from(
                cli.values.get("config").map(|s| s.as_str()).unwrap_or("pia-config.json"),
            );
            let mut cfg = pageindex2gpt_core::pia::config::PiaConfig::default();
            if let Some(r) = cli.values.get("root") {
                cfg.root = std::path::PathBuf::from(r);
            }
            pageindex2gpt_core::pia::config::save(&cfg_path, &cfg)?;
            println!("{}", serde_json::json!({"config_path": cfg_path, "root": cfg.root, "http_bind": cfg.http_bind}));
            Ok(())
        }
        "mcp-server" => mcp_server(&cli),
        "mcp-http" => {
            let cfg = if let Some(p) = cli.values.get("config") {
                pageindex2gpt_core::pia::config::load(std::path::Path::new(p))?
            } else if let Ok(p) = std::env::var("PIA_CONFIG") {
                pageindex2gpt_core::pia::config::load(std::path::Path::new(&p))?
            } else {
                pageindex2gpt_core::pia::config::PiaConfig::default()
            };
            let root = cli.values.get("root").map(std::path::PathBuf::from).unwrap_or_else(|| cfg.root.clone());
            let bind = std::env::var("PIA_HTTP_BIND").unwrap_or_else(|_| cfg.http_bind.clone());
            let token = std::env::var(&cfg.bearer_token_env).map_err(|_| format!("missing {} env var", cfg.bearer_token_env))?;
            let auth = pageindex2gpt_core::pia::AuthContext {
                subject: "http-client".to_string(),
                permissions: vec![
                    pageindex2gpt_core::pia::PermissionClass::Read,
                    pageindex2gpt_core::pia::PermissionClass::Register,
                ],
                allowed_scopes: vec!["*".to_string()],
            };
            pageindex2gpt_core::pia::http::serve_http_with_config(root, &bind, token, auth, &cfg)
                .map_err(|e| e.to_string())
        }
        "compress" => compress(&cli, false),
        "search" => search(&cli),
        "benchmark" => benchmark(&cli),
        "experiment" => experiment(&cli),
        _ => Err(usage()),
    }
}

fn main() {
    match Cli::parse().and_then(run) {
        Ok(()) => {}
        Err(error) => {
            let status =
                if error.contains("source not found") || error.contains("source is forgotten") {
                    "NOT_HELD"
                } else if error.contains("source map")
                    || error.contains("SHA-256 mismatch")
                    || error.contains("integrity")
                {
                    "CORRUPT"
                } else if error.contains("range") || error.contains("resolution") {
                    "INVALID_RANGE"
                } else {
                    "CORRUPT"
                };
            println!(
                "{}",
                serde_json::json!({
                    "status": status,
                    "missing": [error],
                    "integrity": {"source_map_verified": false}
                })
            );
            std::process::exit(2);
        }
    }
}
