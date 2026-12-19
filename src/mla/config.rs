use std::fs;
use std::path::Path;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MlaConfig {
    pub config_version: u32,
    pub root: std::path::PathBuf,
    pub http_bind: String,
    pub bearer_token_env: String,
    pub max_request_bytes: usize,
    pub timeout_secs: u64,
    pub max_concurrent_conns: usize,
}

impl Default for MlaConfig {
    fn default() -> Self {
        Self {
            config_version: 1,
            root: "MemoryLibrary".into(),
            http_bind: "127.0.0.1:18130".into(),
            bearer_token_env: "MLA_HTTP_TOKEN".into(),
            max_request_bytes: 4 * 1024 * 1024,
            timeout_secs: 604_800,
            max_concurrent_conns: 64,
        }
    }
}

pub fn load(path: &Path) -> Result<MlaConfig, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read failed: {}", e))?;
    serde_json::from_str(&text).map_err(|e| format!("parse failed: {}", e))
}

pub fn save(path: &Path, cfg: &MlaConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize failed: {}", e))?;
    fs::write(path, text).map_err(|e| format!("write failed: {}", e))
}
