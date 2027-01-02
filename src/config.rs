use anyhow::{Context, Result};
use hs_utils::db::DbConfig;
use serde::Deserialize;

pub use hs_utils::config::{LogConfig, ServerConfig};

#[derive(Debug, Deserialize, Clone)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub log: LogConfig,
    pub db: DbConfig,
    /// Traces and metrics (hs-utils `otel`). Ships disabled: nothing is
    /// exported until `otel__enabled` is set, with a key or a Collector.
    #[serde(default)]
    pub otel: hs_utils::otel::OtelConfig,
}

/// The image's `config.json`, with `${CONFIG_PATH:-/sandbox}/config.json` merged over it when there
/// is one (it never replaces it), then `__` env vars, then `[SECRET]:` references.
pub fn load() -> Result<AppConfig> {
    let root = hs_utils::config::load_layered_value()?;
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
        let cfg = super::load().unwrap();
        std::env::remove_var("server__apiKey");
        let _ = std::fs::remove_file(&path);
        assert_eq!(cfg.server.api_key, "from-the-secret-file");
    }
}
