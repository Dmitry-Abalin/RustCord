//! Global proxy configuration, SOCKS5/HTTP TCP tunneling, `UDP ASSOCIATE`, and connectivity testing.

pub mod udp;

pub use udp::{test_socks5_udp_associate, VoiceUdpSocket};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyScheme {
    #[default]
    Socks5,
    Http,
}

impl ProxyScheme {
    pub fn label(self) -> &'static str {
        match self {
            Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    /// When enabled, if the proxy is unreachable or times out, fall back to a direct connection.
    pub fallback_to_direct: bool,
    pub connect_timeout_ms: u64,
    pub reconnect_interval_ms: u64,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scheme: ProxyScheme::Socks5,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            username: String::new(),
            password: String::new(),
            fallback_to_direct: true,
            connect_timeout_ms: 5000,
            reconnect_interval_ms: 3000,
        }
    }
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("enabled", &self.enabled)
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("fallback_to_direct", &self.fallback_to_direct)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("reconnect_interval_ms", &self.reconnect_interval_ms)
            .finish()
    }
}

fn percent_encode_userinfo(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        let safe = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if safe {
            out.push(*byte as char);
        } else {
            out.push('%');
            let hi = (byte >> 4) & 0x0f;
            let lo = byte & 0x0f;
            out.push(char::from_digit(u32::from(hi), 16).unwrap_or('0').to_ascii_uppercase());
            out.push(char::from_digit(u32::from(lo), 16).unwrap_or('0').to_ascii_uppercase());
        }
    }
    out
}

pub fn format_host(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        trimmed.to_owned()
    } else if trimmed.parse::<Ipv6Addr>().is_ok() {
        format!("[{trimmed}]")
    } else {
        trimmed.to_owned()
    }
}

impl ProxyConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        if self.host.trim().is_empty() {
            return Err("Proxy host must not be empty");
        }
        if self.port == 0 {
            return Err("Proxy port must be between 1 and 65535");
        }
        if self.connect_timeout_ms < 500 {
            return Err("Connect timeout must be at least 500 ms");
        }
        if self.reconnect_interval_ms < 500 {
            return Err("Reconnect interval must be at least 500 ms");
        }
        Ok(())
    }

    pub fn connect_timeout(&self) -> Duration {
        Duration::from_millis(self.connect_timeout_ms.clamp(500, 60_000))
    }

    pub fn reconnect_interval(&self) -> Duration {
        Duration::from_millis(self.reconnect_interval_ms.clamp(500, 60_000))
    }

    /// Returns the proxy URL (`socks5h://...` or `http://...`) when enabled and valid.
    pub fn proxy_url(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let host = self.host.trim();
        if host.is_empty() || self.port == 0 {
            return None;
        }
        let scheme = match self.scheme {
            ProxyScheme::Socks5 => "socks5h",
            ProxyScheme::Http => "http",
        };
        let host_fmt = format_host(host);
        if self.username.is_empty() && self.password.is_empty() {
            Some(format!("{scheme}://{host_fmt}:{}", self.port))
        } else {
            let user = percent_encode_userinfo(&self.username);
            let pass = percent_encode_userinfo(&self.password);
            Some(format!("{scheme}://{user}:{pass}@{host_fmt}:{}", self.port))
        }
    }

    pub fn reqwest_proxy(&self) -> Option<reqwest::Proxy> {
        let url = self.proxy_url()?;
        let proxy = reqwest::Proxy::all(&url).ok()?;
        Some(proxy.no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1")))
    }

    pub fn summary(&self) -> String {
        if !self.enabled {
            "Direct".to_owned()
        } else {
            format!("{} {}:{}", self.scheme.label(), self.host.trim(), self.port)
        }
    }
}

static CONFIG: OnceLock<RwLock<ProxyConfig>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn config_lock() -> &'static RwLock<ProxyConfig> {
    CONFIG.get_or_init(|| RwLock::new(ProxyConfig::default()))
}

pub fn get() -> ProxyConfig {
    config_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn set(config: ProxyConfig) -> u64 {
    let mut guard = config_lock().write().unwrap_or_else(|e| e.into_inner());
    if *guard != config {
        *guard = config;
        GENERATION.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        GENERATION.load(Ordering::SeqCst)
    }
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

pub fn is_enabled() -> bool {
    config_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .enabled
}

pub fn fallback_to_direct() -> bool {
    config_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .fallback_to_direct
}

/// Applies the active global proxy (or disables system proxies when direct) to a `reqwest::ClientBuilder`.
pub fn apply_reqwest_proxy(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let cfg = get();
    if let Some(proxy) = cfg.reqwest_proxy() {
        builder.proxy(proxy)
    } else {
        builder.no_proxy()
    }
}

/// Checks whether a destination host is a loopback address that should bypass the proxy.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    false
}

/// Connects a TCP stream to `target_host:target_port`, routing through the active global proxy if configured
/// (with direct fallback when `fallback_to_direct` is enabled).
pub async fn connect_tcp(target_host: &str, target_port: u16) -> io::Result<TcpStream> {
    let cfg = get();
    connect_tcp_with(&cfg, target_host, target_port).await
}

pub async fn connect_tcp_with(
    cfg: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> io::Result<TcpStream> {
    if !cfg.enabled || is_loopback_host(target_host) {
        return TcpStream::connect((target_host, target_port)).await;
    }
    let timeout = cfg.connect_timeout();
    match tokio::time::timeout(timeout, connect_via_proxy(cfg, target_host, target_port)).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(err)) => {
            if cfg.fallback_to_direct {
                TcpStream::connect((target_host, target_port)).await.map_err(|direct_err| {
                    io::Error::new(
                        direct_err.kind(),
                        format!("proxy failed ({err}); direct fallback failed ({direct_err})"),
                    )
                })
            } else {
                Err(err)
            }
        }
        Err(_) => {
            let err = io::Error::new(io::ErrorKind::TimedOut, "proxy TCP connect timed out");
            if cfg.fallback_to_direct {
                TcpStream::connect((target_host, target_port)).await.map_err(|direct_err| {
                    io::Error::new(
                        direct_err.kind(),
                        format!("proxy timed out; direct fallback failed ({direct_err})"),
                    )
                })
            } else {
                Err(err)
            }
        }
    }
}

async fn connect_via_proxy(
    cfg: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> io::Result<TcpStream> {
    let proxy_host = cfg.host.trim();
    if proxy_host.is_empty() || cfg.port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid proxy host or port",
        ));
    }
    let stream = TcpStream::connect((proxy_host, cfg.port)).await?;
    let _ = stream.set_nodelay(true);
    match cfg.scheme {
        ProxyScheme::Socks5 => socks5_connect(stream, cfg, target_host, target_port).await,
        ProxyScheme::Http => http_connect(stream, cfg, target_host, target_port).await,
    }
}

pub(crate) async fn socks5_handshake(
    stream: &mut TcpStream,
    cfg: &ProxyConfig,
) -> io::Result<()> {
    let has_auth = !cfg.username.is_empty() || !cfg.password.is_empty();
    let methods: &[u8] = if has_auth {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream.write_all(methods).await?;

    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid SOCKS version: {}", greeting[0]),
        ));
    }
    match greeting[1] {
        0x00 => Ok(()),
        0x02 => {
            let user = cfg.username.as_bytes();
            let pass = cfg.password.as_bytes();
            if user.len() > 255 || pass.len() > 255 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "SOCKS5 username/password exceeds 255 bytes",
                ));
            }
            let mut auth = Vec::with_capacity(3 + user.len() + pass.len());
            auth.push(0x01);
            auth.push(user.len() as u8);
            auth.extend_from_slice(user);
            auth.push(pass.len() as u8);
            auth.extend_from_slice(pass);
            stream.write_all(&auth).await?;

            let mut reply = [0u8; 2];
            stream.read_exact(&mut reply).await?;
            if reply[1] != 0x00 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "SOCKS5 username/password authentication rejected",
                ));
            }
            Ok(())
        }
        0xff => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SOCKS5 proxy rejected all authentication methods",
        )),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported SOCKS5 auth method: {other}"),
        )),
    }
}

async fn socks5_connect(
    mut stream: TcpStream,
    cfg: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> io::Result<TcpStream> {
    socks5_handshake(&mut stream, cfg).await?;

    let clean_host = target_host.trim().trim_start_matches('[').trim_end_matches(']');
    let mut req = Vec::with_capacity(7 + clean_host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]); // VER=5, CMD=CONNECT, RSV=0
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let domain = clean_host.as_bytes();
        if domain.is_empty() || domain.len() > 255 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SOCKS5 target hostname",
            ));
        }
        req.push(0x03);
        req.push(domain.len() as u8);
        req.extend_from_slice(domain);
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req).await?;

    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid SOCKS5 reply version: {}", head[0]),
        ));
    }
    if head[1] != 0x00 {
        return Err(io::Error::other(format!(
            "SOCKS5 CONNECT failed with code {:#x}",
            head[1]
        )));
    }
    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream.read_exact(&mut rest).await?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream.read_exact(&mut rest).await?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut rest = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut rest).await?;
        }
        atyp => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown SOCKS5 reply ATYP {atyp}"),
            ));
        }
    }
    Ok(stream)
}

async fn http_connect(
    stream: TcpStream,
    cfg: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> io::Result<TcpStream> {
    let authority = format!("{}:{target_port}", format_host(target_host));
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !cfg.username.is_empty() || !cfg.password.is_empty() {
        let creds = format!("{}:{}", cfg.username, cfg.password);
        let b64 = base64::engine::general_purpose::STANDARD.encode(creds.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {b64}\r\n"));
    }
    req.push_str("\r\n");

    let mut reader = BufReader::new(stream);
    reader.get_mut().write_all(req.as_bytes()).await?;

    let mut status_line = String::new();
    reader.read_line(&mut status_line).await?;
    let ok = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|code| (200..300).contains(&code));
    if !ok {
        return Err(io::Error::other(format!(
            "HTTP CONNECT failed: {}",
            status_line.trim()
        )));
    }
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    // `BufReader` is only dropped if no unread body bytes exist after `\r\n\r\n`,
    // which holds for HTTP 200 CONNECT responses before TLS ClientHello starts.
    Ok(reader.into_inner())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestResult {
    pub tcp_ok: bool,
    pub tcp_ms: Option<u64>,
    pub tcp_error: Option<String>,
    pub udp_ok: Option<bool>,
    pub udp_error: Option<String>,
}

/// Tests TCP connectivity (via `https://discord.com/api/v9/gateway`) and SOCKS5 `UDP ASSOCIATE`.
pub async fn test_connection(cfg: &ProxyConfig) -> TestResult {
    if let Err(reason) = cfg.validate() {
        return TestResult {
            tcp_ok: false,
            tcp_ms: None,
            tcp_error: Some(reason.to_owned()),
            udp_ok: None,
            udp_error: None,
        };
    }

    let timeout = cfg.connect_timeout();
    let started = Instant::now();
    let mut builder = reqwest::Client::builder()
        .connect_timeout(timeout)
        .timeout(timeout);
    builder = if let Some(proxy) = cfg.reqwest_proxy() {
        builder.proxy(proxy)
    } else {
        builder.no_proxy()
    };

    let (tcp_ok, tcp_ms, tcp_error) = match builder.build() {
        Ok(client) => match client.get("https://discord.com/api/v9/gateway").send().await {
            Ok(resp) if resp.status().is_success() || resp.status().as_u16() < 500 => {
                (true, Some(started.elapsed().as_millis() as u64), None)
            }
            Ok(resp) => (
                false,
                None,
                Some(format!("Discord returned HTTP {}", resp.status())),
            ),
            Err(err) => (false, None, Some(err.to_string())),
        },
        Err(err) => (false, None, Some(err.to_string())),
    };

    let (udp_ok, udp_error) = if cfg.enabled && cfg.scheme == ProxyScheme::Socks5 {
        match tokio::time::timeout(timeout, test_socks5_udp_associate(cfg)).await {
            Ok(Ok(())) => (Some(true), None),
            Ok(Err(err)) => (Some(false), Some(err.to_string())),
            Err(_) => (Some(false), Some("UDP ASSOCIATE timed out".to_owned())),
        }
    } else {
        (None, None)
    };

    TestResult {
        tcp_ok,
        tcp_ms,
        tcp_error,
        udp_ok,
        udp_error,
    }
}

pub(crate) fn parse_socks5_addr(
    buf: &[u8],
    proxy_ip_fallback: IpAddr,
) -> io::Result<(SocketAddr, usize)> {
    if buf.len() < 4 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated SOCKS5 address",
        ));
    }
    let atyp = buf[0];
    match atyp {
        0x01 => {
            if buf.len() < 7 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated SOCKS5 IPv4 address",
                ));
            }
            let mut octets = [0u8; 4];
            octets.copy_from_slice(&buf[1..5]);
            let ip = IpAddr::from(octets);
            let port = u16::from_be_bytes([buf[5], buf[6]]);
            let resolved_ip = if ip.is_unspecified() {
                proxy_ip_fallback
            } else {
                ip
            };
            Ok((SocketAddr::new(resolved_ip, port), 7))
        }
        0x04 => {
            if buf.len() < 19 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated SOCKS5 IPv6 address",
                ));
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&buf[1..17]);
            let ip = IpAddr::from(octets);
            let port = u16::from_be_bytes([buf[17], buf[18]]);
            let resolved_ip = if ip.is_unspecified() {
                proxy_ip_fallback
            } else {
                ip
            };
            Ok((SocketAddr::new(resolved_ip, port), 19))
        }
        0x03 => {
            let len = buf[1] as usize;
            if buf.len() < 2 + len + 2 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated SOCKS5 domain address",
                ));
            }
            let port = u16::from_be_bytes([buf[2 + len], buf[2 + len + 1]]);
            let domain = std::str::from_utf8(&buf[2..2 + len]).unwrap_or("");
            let ip = domain.parse::<IpAddr>().unwrap_or(proxy_ip_fallback);
            Ok((SocketAddr::new(ip, port), 2 + len + 2))
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown SOCKS5 ATYP: {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn proxy_url_formatting_handles_schemes_auth_and_ipv6() {
        let mut cfg = ProxyConfig {
            enabled: true,
            scheme: ProxyScheme::Socks5,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            ..Default::default()
        };
        assert_eq!(cfg.proxy_url().as_deref(), Some("socks5h://127.0.0.1:1080"));

        cfg.scheme = ProxyScheme::Http;
        cfg.host = "::1".to_owned();
        cfg.username = "user@name".to_owned();
        cfg.password = "p:ss/word".to_owned();
        assert_eq!(
            cfg.proxy_url().as_deref(),
            Some("http://user%40name:p%3Ass%2Fword@[::1]:1080")
        );

        cfg.enabled = false;
        assert_eq!(cfg.proxy_url(), None);
    }

    #[test]
    fn validation_and_loopback_detection() {
        let cfg = ProxyConfig {
            enabled: true,
            host: "   ".to_owned(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());

        let ok = ProxyConfig {
            enabled: true,
            host: "127.0.0.1".to_owned(),
            port: 20808,
            ..Default::default()
        };
        assert!(ok.validate().is_ok());

        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("::1"));
        assert!(!is_loopback_host("gateway.discord.gg"));
    }

    #[test]
    fn generation_increments_only_on_change() {
        let base = ProxyConfig::default();
        let g1 = set(base.clone());
        let g2 = set(base);
        assert_eq!(g1, g2);

        let changed = ProxyConfig {
            enabled: true,
            port: 1081,
            ..Default::default()
        };
        let g3 = set(changed);
        assert_eq!(g3, g2 + 1);
        set(ProxyConfig::default());
    }

    #[tokio::test]
    async fn mock_socks5_tcp_and_udp_associate() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut m = [0u8; 3];
            sock.read_exact(&mut m).await.unwrap();
            assert_eq!(m, [0x05, 0x01, 0x00]);
            sock.write_all(&[0x05, 0x00]).await.unwrap();

            let mut head = [0u8; 4];
            sock.read_exact(&mut head).await.unwrap();
            assert_eq!(head[1], 0x03); // UDP ASSOCIATE
            let mut tail = [0u8; 6];
            sock.read_exact(&mut tail).await.unwrap();

            let udp_relay = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let relay_port = udp_relay.local_addr().unwrap().port();
            let mut reply = vec![0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0];
            reply.extend_from_slice(&relay_port.to_be_bytes());
            sock.write_all(&reply).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let cfg = ProxyConfig {
            enabled: true,
            scheme: ProxyScheme::Socks5,
            host: "127.0.0.1".to_owned(),
            port: proxy_addr.port(),
            ..Default::default()
        };
        test_socks5_udp_associate(&cfg).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a live local proxy via RUSTCORD_TEST_PROXY=host:port"]
    async fn live_proxy_check() {
        let raw = std::env::var("RUSTCORD_TEST_PROXY").unwrap_or_else(|_| "127.0.0.1:20808".into());
        let (host, port) = raw.rsplit_once(':').expect("host:port");
        let cfg = ProxyConfig {
            enabled: true,
            scheme: ProxyScheme::Socks5,
            host: host.to_owned(),
            port: port.parse().expect("valid port"),
            fallback_to_direct: false,
            connect_timeout_ms: 8000,
            ..Default::default()
        };
        let res = test_connection(&cfg).await;
        eprintln!("live_proxy_check({raw}): {res:?}");
        assert!(res.tcp_ok, "TCP check failed: {:?}", res.tcp_error);
        assert_eq!(res.udp_ok, Some(true), "UDP check failed: {:?}", res.udp_error);
    }
}
