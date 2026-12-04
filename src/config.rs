use anyhow::{Context, Result};
use hs_utils::config::{apply_env_overrides, deser_u16_or_str, prepare_config};
use hs_utils::db::DbConfig;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize, Clone)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub log: LogConfig,
    pub db: DbConfig,
    /// Traces and metrics (hs-utils `otel`). Ships disabled: nothing is
    /// exported until `otel__enabled` is set, with a key or a Collector.
    #[serde(default)]
    pub otel: hs_utils::otel::OtelConfig,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ServerConfig {
    #[serde(deserialize_with = "deser_u16_or_str")]
    pub port: u16,
    /// Shared secret expected in `X-Api-Key` on every `/api` route. Empty (the committed default)
    /// lets everything through with a startup warning, which is fine for `docker compose up` and
    /// never for a deployed stack, where it arrives as `server__apiKey=[SECRET]:/run/secrets/…`.
    #[serde(default, rename = "apiKey")]
    pub api_key: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct LogConfig {
    pub level: String,
}

pub fn load() -> Result<AppConfig> {
    let path = std::env::var("CONFIG_PATH").unwrap_or_else(|_| "config.json".to_string());
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("Failed to read config file: {}", path))?;
    let root: Value = serde_json::from_str(&text).context("Failed to parse config.json")?;
    finish(root)
}

/// Env overrides first, THEN `[SECRET]:` resolution (`prepare_config`), so a secret supplied as
/// `server__apiKey=[SECRET]:/run/secrets/…` is resolved on the final value instead of being kept
/// verbatim (the order `hs_utils::config::load_layered_value` uses).
fn finish(mut root: Value) -> Result<AppConfig> {
    apply_env_overrides(&mut root);
    prepare_config(&mut root);
    serde_json::from_value(root).context("Failed to deserialize config")
}

#[cfg(test)]
mod tests {
    #[test]
    fn committed_config_parses_with_an_empty_api_key() {
        let mut root: serde_json::Value =
            serde_json::from_str(include_str!("../config.json")).unwrap();
        hs_utils::config::prepare_config(&mut root);
        let cfg: super::AppConfig = serde_json::from_value(root).unwrap();
        assert_eq!(cfg.server.port, 3000);
        assert_eq!(cfg.server.api_key, "");
    }

    #[test]
    fn env_override_holding_a_secret_reference_is_resolved() {
        let path = std::env::temp_dir().join(format!("api-key-{}", std::process::id()));
        std::fs::write(&path, "from-the-secret-file\n").unwrap();
        // The only test that touches the process env, and only this key.
        std::env::set_var("server__apiKey", format!("[SECRET]:{}", path.display()));
        let root: serde_json::Value = serde_json::from_str(include_str!("../config.json")).unwrap();
        let cfg = super::finish(root).unwrap();
        std::env::remove_var("server__apiKey");
        let _ = std::fs::remove_file(&path);
        assert_eq!(cfg.server.api_key, "from-the-secret-file");
    }
}
