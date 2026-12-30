use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;

pub const DEFAULT_BIND_ADDRESS: &str = "0.0.0.0";
pub const DEFAULT_PORT: u16 = 18000;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    pub bind_address: String,
    pub port: u16,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            bind_address: DEFAULT_BIND_ADDRESS.into(),
            port: DEFAULT_PORT,
        }
    }
}

impl NetworkConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.bind_address
            .parse::<IpAddr>()
            .map_err(|e| format!("invalid network.bind_address '{}': {}", self.bind_address, e))?;
        if self.port == 0 {
            return Err("invalid network.port: must be in 1..=65535".to_string());
        }
        Ok(())
    }

    pub fn socket_addr_string(&self) -> Result<String, String> {
        self.validate()?;
        let ip: IpAddr = self
            .bind_address
            .parse()
            .map_err(|e| format!("invalid network.bind_address '{}': {}", self.bind_address, e))?;
        Ok(SocketAddr::new(ip, self.port).to_string())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MlaConfig {
    pub config_version: u32,
    pub root: std::path::PathBuf,
    pub network: NetworkConfig,
    /// Legacy compatibility field (kept for older `mla-config.json` files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_bind: Option<String>,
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
            network: NetworkConfig::default(),
            http_bind: None,
            bearer_token_env: "MLA_HTTP_TOKEN".into(),
            max_request_bytes: 4 * 1024 * 1024,
            timeout_secs: 60,
            max_concurrent_conns: 64,
        }
    }
}

fn validate_socket_addr_str(raw: &str, source: &str) -> Result<String, String> {
    let addr: SocketAddr = raw
        .parse()
        .map_err(|e| format!("invalid bind address '{}' from {}: {}", raw, source, e))?;
    if addr.port() == 0 {
        return Err(format!("invalid port 0 in '{}' from {}", raw, source));
    }
    Ok(addr.to_string())
}

impl MlaConfig {
    /// Strict validation with no silent fallback.
    pub fn validate(&self) -> Result<(), String> {
        self.network.validate()?;
        if let Some(ref hb) = self.http_bind {
            validate_socket_addr_str(hb, "config.http_bind")?;
        }
        Ok(())
    }

    /// Resolve bind address with strict precedence:
    /// 1. Explicit CLI (`--bind`, or `--bind-address` / `--port`)
    /// 2. Environment variable (`MLA_HTTP_BIND`)
    /// 3. JSON config (`network.bind_address` + `network.port`, or legacy `http_bind`)
    /// 4. Internal default (`0.0.0.0:18000`)
    pub fn resolve_bind_addr(
        &self,
        cli_bind: Option<&str>,
        cli_bind_address: Option<&str>,
        cli_port: Option<&str>,
        env_bind: Option<&str>,
    ) -> Result<String, String> {
        if let Some(raw) = cli_bind {
            return validate_socket_addr_str(raw, "CLI --bind");
        }
        if cli_bind_address.is_some() || cli_port.is_some() {
            let base_ip = cli_bind_address.unwrap_or(&self.network.bind_address);
            let ip: IpAddr = base_ip
                .parse()
                .map_err(|e| format!("invalid CLI --bind-address '{}': {}", base_ip, e))?;
            let port: u16 = match cli_port {
                Some(p) => p
                    .parse::<u16>()
                    .map_err(|e| format!("invalid CLI --port '{}': {}", p, e))?,
                None => self.network.port,
            };
            if port == 0 {
                return Err("invalid CLI --port: must be in 1..=65535".to_string());
            }
            return Ok(SocketAddr::new(ip, port).to_string());
        }
        if let Some(raw) = env_bind {
            return validate_socket_addr_str(raw, "env MLA_HTTP_BIND");
        }
        if let Some(ref legacy) = self.http_bind {
            if self.network == NetworkConfig::default() {
                return validate_socket_addr_str(legacy, "config.http_bind");
            }
        }
        self.network.socket_addr_string()
    }
}

pub fn load(path: &Path) -> Result<MlaConfig, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read failed: {}", e))?;
    let cfg: MlaConfig = serde_json::from_str(&text).map_err(|e| format!("parse failed: {}", e))?;
    cfg.validate()?;
    Ok(cfg)
}

pub fn save(path: &Path, cfg: &MlaConfig) -> Result<(), String> {
    cfg.validate()?;
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize failed: {}", e))?;
    fs::write(path, text).map_err(|e| format!("write failed: {}", e))
}
