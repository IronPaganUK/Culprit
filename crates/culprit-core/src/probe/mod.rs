//! Reachability probes: ICMP echo (without admin rights), TCP-connect fallback,
//! TTL-limited probes for finding the provider hop, and a raw DNS check.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as sys;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use self::unix as sys;

/// Echo payload size. Small on purpose, to stay light on the network.
pub const PAYLOAD: usize = 32;
/// Bytes on the wire for one echo in one direction: Ethernet 14 + IP 20 + ICMP 8 + payload.
pub const ECHO_WIRE_BYTES: i64 = 14 + 20 + 8 + PAYLOAD as i64;

/// Counts every byte Culprit itself puts on (or takes off) the wire.
#[derive(Clone, Default)]
pub struct SelfMeter(Arc<AtomicI64>);

impl SelfMeter {
    pub fn add(&self, n: i64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }
    /// Take the bytes counted since the last call.
    pub fn take(&self) -> i64 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

/// How a target is probed. Some networks block ICMP; then we time TCP connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Icmp,
    Tcp(u16),
}

#[derive(Clone)]
pub struct Prober {
    pub meter: SelfMeter,
    timeout: Duration,
}

impl Prober {
    pub fn new(meter: SelfMeter) -> Self {
        Prober { meter, timeout: Duration::from_millis(1000) }
    }

    /// One echo. Returns round-trip time in ms, or None when lost.
    pub async fn icmp(&self, ip: Ipv4Addr) -> Option<f64> {
        let timeout = self.timeout;
        let r = sys::echo(ip, None, timeout).await;
        self.meter.add(ECHO_WIRE_BYTES);
        match r {
            Some(EchoReply { from, rtt_ms, kind: ReplyKind::Echo }) if from == ip => {
                self.meter.add(ECHO_WIRE_BYTES);
                Some(rtt_ms)
            }
            _ => None,
        }
    }

    /// TCP connect timing. A refused connection still proves the host is reachable.
    pub async fn tcp(&self, ip: Ipv4Addr, port: u16) -> Option<f64> {
        let t = Instant::now();
        let addr = SocketAddr::new(IpAddr::V4(ip), port);
        // SYN + SYN/ACK + ACK + RST/FIN, roughly 4 x 66 bytes.
        self.meter.add(264);
        match tokio::time::timeout(self.timeout, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(_stream)) => Some(t.elapsed().as_secs_f64() * 1000.0),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => Some(t.elapsed().as_secs_f64() * 1000.0),
            _ => None,
        }
    }

    pub async fn probe(&self, ip: Ipv4Addr, m: Method) -> Option<f64> {
        match m {
            Method::Icmp => self.icmp(ip).await,
            Method::Tcp(p) => self.tcp(ip, p).await,
        }
    }

    /// Pick a working method for a target: ICMP first, then TCP 443, then TCP 53.
    pub async fn choose_method(&self, ip: Ipv4Addr, tcp_ports: &[u16]) -> Option<Method> {
        for _ in 0..3 {
            if self.icmp(ip).await.is_some() {
                return Some(Method::Icmp);
            }
        }
        for p in tcp_ports {
            if self.tcp(ip, *p).await.is_some() {
                return Some(Method::Tcp(*p));
            }
        }
        None
    }

    /// Find the first hop beyond the router: send TTL-limited echoes towards `dest`
    /// and return the first public (or CGNAT) address that answers.
    pub async fn discover_provider_hop(&self, dest: Ipv4Addr, gateway: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
        if let Some(hops) = sys::traceroute_hops(dest, 6, self.timeout).await {
            self.meter.add(ECHO_WIRE_BYTES * 2 * hops.len() as i64);
            return hops.into_iter().flatten().find(|h| Some(*h) != gateway && is_provider_side(*h));
        }
        for ttl in 2..=6u8 {
            let r = sys::echo(dest, Some(ttl), self.timeout).await;
            self.meter.add(ECHO_WIRE_BYTES);
            if let Some(r) = r {
                self.meter.add(ECHO_WIRE_BYTES);
                if Some(r.from) != gateway && is_provider_side(r.from) {
                    return Some(r.from);
                }
                if r.kind == ReplyKind::Echo {
                    break; // reached the destination without seeing a provider hop
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReplyKind {
    Echo,
    TtlExpired,
}

#[derive(Debug, Clone, Copy)]
pub struct EchoReply {
    pub from: Ipv4Addr,
    pub rtt_ms: f64,
    pub kind: ReplyKind,
}

/// RFC 1918 private, loopback and link-local addresses are on the home side.
/// CGNAT (100.64.0.0/10) belongs to the provider.
pub fn is_provider_side(ip: Ipv4Addr) -> bool {
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast())
}

pub fn is_cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..128).contains(&o[1])
}

// ---------------------------------------------------------------------------
// DNS: a raw A-record query over UDP so we time the resolver itself,
// not the OS cache, and know exactly how many bytes we used.
// ---------------------------------------------------------------------------

pub async fn dns_check(server: Option<IpAddr>, host: &str, meter: &SelfMeter) -> Option<f64> {
    let t = Instant::now();
    let Some(server) = server else {
        // No known resolver: fall back to the OS resolver.
        let r = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host, 443))).await;
        meter.add(150);
        return match r {
            Ok(Ok(it)) => it.into_iter().next().map(|_| t.elapsed().as_secs_f64() * 1000.0),
            _ => None,
        };
    };
    let id: u16 = rand::random();
    let q = build_query(id, host);
    let bind: SocketAddr = if server.is_ipv4() { "0.0.0.0:0".parse().unwrap() } else { "[::]:0".parse().unwrap() };
    let sock = tokio::net::UdpSocket::bind(bind).await.ok()?;
    sock.send_to(&q, SocketAddr::new(server, 53)).await.ok()?;
    meter.add(q.len() as i64 + 42);
    let mut buf = [0u8; 1500];
    let res = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (n, from) = sock.recv_from(&mut buf).await.ok()?;
            if from.ip() == server && n >= 12 && u16::from_be_bytes([buf[0], buf[1]]) == id {
                return Some(n);
            }
        }
    })
    .await;
    let n = res.ok().flatten()?;
    meter.add(n as i64 + 42);
    let rcode = buf[3] & 0x0f;
    let answers = u16::from_be_bytes([buf[6], buf[7]]);
    if rcode == 0 && answers > 0 {
        Some(t.elapsed().as_secs_f64() * 1000.0)
    } else {
        None
    }
}

fn build_query(id: u16, host: &str) -> Vec<u8> {
    let mut q = Vec::with_capacity(32 + host.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD, 1 question
    for label in host.trim_end_matches('.').split('.') {
        q.push(label.len().min(63) as u8);
        q.extend_from_slice(&label.as_bytes()[..label.len().min(63)]);
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]); // root, type A, class IN
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_side_rules() {
        assert!(!is_provider_side("192.168.1.254".parse().unwrap()));
        assert!(!is_provider_side("10.0.0.1".parse().unwrap()));
        assert!(!is_provider_side("172.16.4.1".parse().unwrap()));
        assert!(is_provider_side("100.64.0.1".parse().unwrap()), "CGNAT is the provider");
        assert!(is_cgnat("100.127.255.1".parse().unwrap()));
        assert!(is_provider_side("31.55.185.1".parse().unwrap()));
    }

    #[test]
    fn dns_query_shape() {
        let q = build_query(0xabcd, "www.wikipedia.org");
        assert_eq!(&q[..2], &[0xab, 0xcd]);
        assert_eq!(q[12], 3);
        assert_eq!(&q[13..16], b"www");
        assert_eq!(&q[q.len() - 5..], &[0, 0, 1, 0, 1]);
    }
}
