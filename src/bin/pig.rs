use pageindex2gpt_core::compression::{measure, CompressionConfig, CompressionStore};
use pageindex2gpt_core::resolution::{MemoryStore, ReadRequest, Resolution};
use pageindex2gpt_core::source::{sha256_hex, ByteRange};
use pageindex2gpt_core::{BitBuffer, BitRange};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::PathBuf;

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
    "usage: pig <inspect|children|read|compress|benchmark|experiment> --source-sha SHA [--root GPTMEM_ROOT]\n\
inspect: verify source identity, Source Map shape and one-pass parser anchors\n\
children: list structural children; --node-id selects a parent\n\
read: --resolution R0|R1|R2|R3|RAW; R2/R3 use --ordinal or --node-id; RAW needs --byte-start/--byte-end or --bit-start/--bit-end\n\
compress: build reference artifact; --artifact PATH is optional\n\
benchmark: compare raw zstd, fixed-byte-ID zstd, stage1 and stage1+zstd with range I/O\n\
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

fn print_json<T: Serialize>(value: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|error| error.to_string())?
    );
    Ok(())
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
    let output = serde_json::json!({
        "status": "OK",
        "source_sha256": hash,
        "resolution": "R1",
        "cursor": cursor,
        "next_cursor": next_cursor,
        "children": &all[cursor.min(all.len())..end],
        "missing": [],
        "integrity": {"source_sha256": hash, "total_children": all.len(), "semantic_top_k": false}
    });
    print_json(&output)
}

fn read(cli: &Cli) -> Result<(), String> {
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
    print_json(&response)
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

fn compress(cli: &Cli, benchmark: bool) -> Result<(), String> {
    let (hash, bits, identity) = read_all_bits(cli)?;
    let config = CompressionConfig::default();
    let store =
        CompressionStore::compress(identity, &bits, &config).map_err(|error| error.to_string())?;
    if let Some(path) = cli.value("artifact") {
        fs::write(
            path,
            store.to_json_bytes().map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    }
    let restored = store.restore_all().map_err(|error| error.to_string())?;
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
        "raw_bytes": bits.byte_len(),
        "valid_bits": bits.bit_len,
        "stage1_encoded_bytes": store.stage1_encoded_bytes(),
        "stage2_payload_bytes": store.frames.iter().map(|frame| frame.payload.len()).sum::<usize>(),
        "stage2_total_bytes": stage2_total_bytes,
        "position_index_bytes": store.position_index_bytes(),
        "search_index_bytes": store.search_index_bytes(),
        "artifact": cli.value("artifact"),
        "full_restore": {"byte_exact": restored.bits == bits, "sha256": sha256_hex(&restored.bits.to_bytes()), "frames_read": restored.frames_read, "physical_bytes_read": restored.physical_bytes_read}
    });
    if benchmark {
        return print_json(&output);
    }
    print_json(&output)
}

fn benchmark(cli: &Cli) -> Result<(), String> {
    let (_hash, bits, identity) = read_all_bits(cli)?;
    let mut ranges = Vec::new();
    let short = bits.bit_len.min(4096);
    ranges.push(BitRange::new(0, short).map_err(|error| error.to_string())?);
    if bits.bit_len > 8192 {
        let middle = bits.bit_len / 2;
        ranges.push(
            BitRange::new(
                middle.saturating_sub(1024),
                (middle + 3072).min(bits.bit_len),
            )
            .map_err(|error| error.to_string())?,
        );
        ranges.push(
            BitRange::new(bits.bit_len.saturating_sub(4096), bits.bit_len)
                .map_err(|error| error.to_string())?,
        );
    }
    let measurements = measure(identity, &bits, &CompressionConfig::default(), &ranges)
        .map_err(|error| error.to_string())?;
    print_json(&measurements)
}

fn experiment(cli: &Cli) -> Result<(), String> {
    let (hash, bits, identity) = read_all_bits(cli)?;
    let report =
        pageindex2gpt_core::experiments::run(identity, &bits, &CompressionConfig::default())
            .map_err(|error| error.to_string())?;
    print_json(&serde_json::json!({
        "status": report.get("status").and_then(serde_json::Value::as_str).unwrap_or("UNKNOWN"),
        "source_sha256": hash,
        "experiment": report
    }))
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command.as_str() {
        "inspect" => inspect(&cli),
        "children" => children(&cli),
        "read" => read(&cli),
        "compress" => compress(&cli, false),
        "benchmark" => benchmark(&cli),
        "experiment" => experiment(&cli),
        _ => Err(usage()),
    }
}

fn main() {
    match Cli::parse().and_then(run) {
        Ok(()) => {}
        Err(error) => {
            let status = if error.contains("source not found") {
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
