//! Persistence for RustCord's proxy settings (`proxy.json` under the config directory)
//! and conversion to `wry::ProxyConfig` for WebView2 surfaces.

use rc_proxy::{format_host, ProxyConfig, ProxyScheme};
use std::path::PathBuf;

pub fn path() -> Option<PathBuf> {
    crate::paths::config_dir().map(|d| d.join("proxy.json"))
}

pub fn load_into_runtime() {
    let Some(path) = path() else { return };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    match serde_json::from_str::<ProxyConfig>(&text) {
        Ok(cfg) => {
            rc_proxy::set(cfg);
        }
        Err(err) => {
            log::warn!("proxy: failed to parse {}: {err}", path.display());
        }
    }
}

pub fn save(cfg: &ProxyConfig) -> Result<(), String> {
    cfg.validate().map_err(str::to_owned)?;
    let path = path().ok_or_else(|| "No config directory available".to_owned())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    rc_proxy::set(cfg.clone());
    Ok(())
}

pub fn wry_proxy_config() -> Option<wry::ProxyConfig> {
    let cfg = rc_proxy::get();
    if !cfg.enabled {
        return None;
    }
    let host = cfg.host.trim();
    if host.is_empty() || cfg.port == 0 {
        return None;
    }
    let endpoint = wry::ProxyEndpoint {
        host: format_host(host),
        port: cfg.port.to_string(),
    };
    Some(match cfg.scheme {
        ProxyScheme::Socks5 => wry::ProxyConfig::Socks5(endpoint),
        ProxyScheme::Http => wry::ProxyConfig::Http(endpoint),
    })
}
