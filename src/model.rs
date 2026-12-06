//! Runtime model helpers; the persisted schema lives in `crabot-config`.

pub use crabot_config::model::*;

use std::path::PathBuf;

/// Loads providers from `~/.crabot/models.ron`.
pub fn load_models() -> ModelList {
    let path = models_ron_path();
    if let Some(models) = crate::atomic::load_ron(&path) {
        return models;
    }
    // First boot (or an unreadable file): seed the compiled-in defaults.
    let defaults = crate::setup::default_models();
    if let Err(e) = crate::atomic::write_atomic(&path, defaults.as_bytes()) {
        tracing::warn!(path = %path.display(), "failed to seed default models.ron: {e}");
    }
    ron::from_str(defaults).unwrap_or_default()
}

/// If `api_key` is an environment variable name, resolve it to the actual value.
/// Otherwise return the literal string as-is.
pub fn resolve_api_key(api_key: &str) -> String {
    std::env::var(api_key).unwrap_or_else(|_| api_key.to_string())
}

/// Fetch available model IDs from a provider's `/models` endpoint.
pub async fn fetch_available_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let api_key = resolve_api_key(api_key);
    let url = if base_url.ends_with('/') {
        format!("{}models", base_url)
    } else {
        format!("{}/models", base_url)
    };
    let client = reqwest::Client::builder()
        .user_agent(crate::app_title())
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    let resp = client
        .get(&url)
        .header("Content-Type", "application/json")
        .bearer_auth(&api_key)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;
    if !status.is_success() {
        let detail = body.chars().take(200).collect::<String>();
        return Err(format!("HTTP {status}: {detail}"));
    }
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Invalid JSON: {e}"))?;
    let models = json["data"]
        .as_array()
        .ok_or_else(|| "Invalid response format: missing 'data' array".to_string())?;
    let ids: Vec<String> = models
        .iter()
        .filter_map(|m| m["id"].as_str().map(String::from))
        .collect();
    Ok(ids)
}

fn models_ron_path() -> PathBuf {
    crate::setup::config_dir().join("models.ron")
}
