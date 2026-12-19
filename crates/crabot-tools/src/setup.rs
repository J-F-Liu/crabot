//! Config-directory location, the embedded default tool/MCP configs, and the
//! process-level rustls provider the HTTP clients need.

use std::path::PathBuf;

/// Embedded default custom-tools configuration.
pub fn default_tools() -> &'static str {
    include_str!("../assets/tools.ron")
}

/// Embedded default MCP-server configuration.
pub fn default_mcp() -> &'static str {
    include_str!("../assets/mcp.ron")
}

/// The crabot config directory (`~/.crabot`), falling back to a cwd-relative
/// `.crabot` when no home directory is available.
pub fn config_dir() -> PathBuf {
    home::home_dir().unwrap_or_default().join(".crabot")
}

/// Install rustls' process-level crypto provider.
///
/// `reqwest` is built with `rustls-no-provider` (see `Cargo.toml`), so this
/// must run before the first HTTPS client is created. Idempotent: `install_default`
/// only errors when a provider is already installed (bashkit installs this one).
/// Tool clients call it lazily; the host may also call it once at startup.
pub fn install_crypto_provider() {
    // Ring is kept for build speed; aws-lc-rs is the only provider with PQ support.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
