use std::time::Duration;

pub struct Config {
    pub listen_addr: String,
    pub token: Vec<u8>,
    pub cache_ttl: Duration,
    pub cli_path: String,
    pub cli_timeout: Duration,
    pub cli_concurrency: usize,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let token = match std::env::var("BRIDGE_TOKEN_FILE") {
            Ok(path) if !path.is_empty() => std::fs::read(&path)
                .map_err(|e| format!("failed to read BRIDGE_TOKEN_FILE {path}: {e}"))?,
            _ => std::env::var("BRIDGE_TOKEN")
                .map(String::into_bytes)
                .map_err(|_| {
                    "no client token configured: set BRIDGE_TOKEN_FILE or BRIDGE_TOKEN".to_string()
                })?,
        };
        let token = token.trim_ascii().to_vec();
        if token.is_empty() {
            return Err("configured client token is empty".to_string());
        }

        Ok(Config {
            listen_addr: std::env::var("BRIDGE_LISTEN_ADDR")
                .unwrap_or_else(|_| "0.0.0.0:8080".to_string()),
            token,
            cache_ttl: Duration::from_secs(env_u64("BRIDGE_CACHE_TTL_SECS", 60)?),
            cli_path: std::env::var("BRIDGE_CLI_PATH").unwrap_or_else(|_| "pass-cli".to_string()),
            cli_timeout: Duration::from_secs(env_u64("BRIDGE_CLI_TIMEOUT_SECS", 30)?.max(1)),
            cli_concurrency: env_u64("BRIDGE_CLI_CONCURRENCY", 4)?.max(1) as usize,
        })
    }
}

fn env_u64(name: &str, default: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Ok(v) => v
            .trim()
            .parse()
            .map_err(|e| format!("invalid {name}={v:?}: {e}")),
        Err(_) => Ok(default),
    }
}
