//! Voice / Go Live UDP socket with RFC 1928/1929 SOCKS5 `UDP ASSOCIATE` and direct fallback.

use crate::{parse_socks5_addr, socks5_handshake, ProxyConfig, ProxyScheme};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpStream, UdpSocket};

pub struct VoiceUdpSocket {
    udp: UdpSocket,
    relay: Option<SocketAddr>,
    target: Option<SocketAddr>,
    control_closed: Arc<AtomicBool>,
    fallback_to_direct: bool,
}

impl VoiceUdpSocket {
    /// Opens a UDP socket bound to `0.0.0.0:0` (or `[::]:0`), associating with the active SOCKS5 proxy
    /// when configured (falling back to direct UDP if enabled and association fails).
    pub async fn bind(cfg: &ProxyConfig, prefer_v6: bool) -> io::Result<Self> {
        let bind_addr: SocketAddr = if prefer_v6 {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        } else {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        };
        let udp = UdpSocket::bind(bind_addr).await?;

        if !cfg.enabled || cfg.scheme != ProxyScheme::Socks5 {
            return Ok(Self {
                udp,
                relay: None,
                target: None,
                control_closed: Arc::new(AtomicBool::new(false)),
                fallback_to_direct: cfg.fallback_to_direct,
            });
        }

        match tokio::time::timeout(cfg.connect_timeout(), associate_udp(cfg, &udp)).await {
            Ok(Ok((relay, control_closed))) => Ok(Self {
                udp,
                relay: Some(relay),
                target: None,
                control_closed,
                fallback_to_direct: cfg.fallback_to_direct,
            }),
            Ok(Err(err)) => {
                if cfg.fallback_to_direct {
                    Ok(Self {
                        udp,
                        relay: None,
                        target: None,
                        control_closed: Arc::new(AtomicBool::new(false)),
                        fallback_to_direct: true,
                    })
                } else {
                    Err(err)
                }
            }
            Err(_) => {
                if cfg.fallback_to_direct {
                    Ok(Self {
                        udp,
                        relay: None,
                        target: None,
                        control_closed: Arc::new(AtomicBool::new(false)),
                        fallback_to_direct: true,
                    })
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "SOCKS5 UDP ASSOCIATE timed out",
                    ))
                }
            }
        }
    }

    pub fn is_proxied(&self) -> bool {
        self.relay.is_some()
    }

    pub fn control_closed(&self) -> bool {
        self.control_closed.load(Ordering::Relaxed)
    }

    pub fn fallback_to_direct(&self) -> bool {
        self.fallback_to_direct
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.udp.local_addr()
    }

    pub async fn writable(&self) -> io::Result<()> {
        self.udp.writable().await
    }

    pub fn set_recv_buffer_size(&self, size: usize) -> io::Result<()> {
        let sock_ref = socket2::SockRef::from(&self.udp);
        sock_ref.set_recv_buffer_size(size)
    }

    pub fn set_send_buffer_size(&self, size: usize) -> io::Result<()> {
        let sock_ref = socket2::SockRef::from(&self.udp);
        sock_ref.set_send_buffer_size(size)
    }

    pub async fn connect(&mut self, target: SocketAddr) -> io::Result<()> {
        self.target = Some(target);
        if self.relay.is_none() {
            self.udp.connect(target).await?;
        }
        Ok(())
    }

    pub async fn send(&self, payload: &[u8]) -> io::Result<usize> {
        if self.relay.is_none() {
            return self.udp.send(payload).await;
        }
        let target = self
            .target
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "UDP target not set"))?;
        self.send_to(payload, target).await
    }

    pub fn try_send(&self, payload: &[u8]) -> io::Result<usize> {
        let Some(relay) = self.relay else {
            return self.udp.try_send(payload);
        };
        let target = self
            .target
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "UDP target not set"))?;
        let packet = encode_udp_header(target, payload);
        self.udp.try_send_to(&packet, relay)?;
        Ok(payload.len())
    }

    pub async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        if self.relay.is_none() {
            return self.udp.recv(buf).await;
        }
        let (n, _) = self.recv_from(buf).await?;
        Ok(n)
    }

    pub fn try_recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(relay) = self.relay else {
            return self.udp.try_recv(buf);
        };
        let mut raw = vec![0u8; buf.len() + 264];
        loop {
            let (n, src) = self.udp.try_recv_from(&mut raw)?;
            if src != relay {
                continue;
            }
            let Ok((_, payload_offset)) = decode_udp_header(&raw[..n], relay.ip()) else {
                continue;
            };
            let payload = &raw[payload_offset..n];
            let copy_len = payload.len().min(buf.len());
            buf[..copy_len].copy_from_slice(&payload[..copy_len]);
            return Ok(copy_len);
        }
    }

    pub async fn send_to(&self, payload: &[u8], target: SocketAddr) -> io::Result<usize> {
        let Some(relay) = self.relay else {
            return self.udp.send_to(payload, target).await;
        };
        let packet = encode_udp_header(target, payload);
        self.udp.send_to(&packet, relay).await?;
        Ok(payload.len())
    }

    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let Some(relay) = self.relay else {
            return self.udp.recv_from(buf).await;
        };
        let mut raw = vec![0u8; buf.len() + 264];
        loop {
            let (n, src) = self.udp.recv_from(&mut raw).await?;
            if src != relay {
                continue;
            }
            let Ok((origin, payload_offset)) = decode_udp_header(&raw[..n], relay.ip()) else {
                continue;
            };
            let payload = &raw[payload_offset..n];
            let copy_len = payload.len().min(buf.len());
            buf[..copy_len].copy_from_slice(&payload[..copy_len]);
            return Ok((copy_len, origin));
        }
    }
}

pub async fn test_socks5_udp_associate(cfg: &ProxyConfig) -> io::Result<()> {
    let udp = UdpSocket::bind("127.0.0.1:0").await?;
    let (_relay, _closed) = associate_udp(cfg, &udp).await?;
    Ok(())
}

async fn associate_udp(
    cfg: &ProxyConfig,
    udp: &UdpSocket,
) -> io::Result<(SocketAddr, Arc<AtomicBool>)> {
    let proxy_host = cfg.host.trim();
    if proxy_host.is_empty() || cfg.port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid proxy host or port",
        ));
    }

    let mut ctrl = TcpStream::connect((proxy_host, cfg.port)).await?;
    let proxy_ip = ctrl.peer_addr()?.ip();
    socks5_handshake(&mut ctrl, cfg).await?;

    let local = udp.local_addr()?;
    let mut req = Vec::with_capacity(22);
    req.extend_from_slice(&[0x05, 0x03, 0x00]); // VER=5, CMD=UDP ASSOCIATE, RSV=0
    match local.ip() {
        IpAddr::V4(v4) => {
            req.push(0x01);
            req.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            req.push(0x04);
            req.extend_from_slice(&v6.octets());
        }
    }
    req.extend_from_slice(&local.port().to_be_bytes());
    ctrl.write_all(&req).await?;

    let mut head = [0u8; 4];
    ctrl.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid SOCKS5 reply version: {}", head[0]),
        ));
    }
    if head[1] != 0x00 {
        return Err(io::Error::other(format!(
            "SOCKS5 UDP ASSOCIATE failed with code {:#x}",
            head[1]
        )));
    }

    let mut addr_buf = vec![head[3]];
    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            ctrl.read_exact(&mut rest).await?;
            addr_buf.extend_from_slice(&rest);
        }
        0x04 => {
            let mut rest = [0u8; 18];
            ctrl.read_exact(&mut rest).await?;
            addr_buf.extend_from_slice(&rest);
        }
        0x03 => {
            let mut len = [0u8; 1];
            ctrl.read_exact(&mut len).await?;
            addr_buf.push(len[0]);
            let mut rest = vec![0u8; len[0] as usize + 2];
            ctrl.read_exact(&mut rest).await?;
            addr_buf.extend_from_slice(&rest);
        }
        atyp => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown SOCKS5 ATYP: {atyp}"),
            ));
        }
    }
    let (relay, _) = parse_socks5_addr(&addr_buf, proxy_ip)?;

    let closed = Arc::new(AtomicBool::new(false));
    let closed_flag = Arc::clone(&closed);
    tokio::spawn(async move {
        let mut sink = [0u8; 64];
        loop {
            match ctrl.read(&mut sink).await {
                Ok(0) | Err(_) => {
                    closed_flag.store(true, Ordering::Relaxed);
                    break;
                }
                Ok(_) => {}
            }
        }
    });

    Ok((relay, closed))
}

fn encode_udp_header(target: SocketAddr, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + payload.len());
    out.extend_from_slice(&[0x00, 0x00, 0x00]); // RSV=0, FRAG=0
    match target.ip() {
        IpAddr::V4(v4) => {
            out.push(0x01);
            out.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            out.push(0x04);
            out.extend_from_slice(&v6.octets());
        }
    }
    out.extend_from_slice(&target.port().to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn decode_udp_header(packet: &[u8], fallback_ip: IpAddr) -> io::Result<(SocketAddr, usize)> {
    if packet.len() < 4 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated SOCKS5 UDP packet",
        ));
    }
    if packet[2] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "fragmented SOCKS5 UDP packets are unsupported",
        ));
    }
    let (origin, addr_len) = parse_socks5_addr(&packet[3..], fallback_ip)?;
    Ok((origin, 3 + addr_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_header_roundtrip_v4_and_v6() {
        let v4: SocketAddr = "198.51.100.12:50001".parse().unwrap();
        let pkt = encode_udp_header(v4, b"hello");
        let (addr, off) = decode_udp_header(&pkt, IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        assert_eq!(addr, v4);
        assert_eq!(&pkt[off..], b"hello");

        let v6: SocketAddr = "[2001:db8::1]:50002".parse().unwrap();
        let pkt6 = encode_udp_header(v6, b"world");
        let (addr6, off6) = decode_udp_header(&pkt6, IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        assert_eq!(addr6, v6);
        assert_eq!(&pkt6[off6..], b"world");
    }
}
