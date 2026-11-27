//! macOS / Linux ICMP via unprivileged datagram sockets (surge-ping).
//! On Linux this needs `net.ipv4.ping_group_range` to include the user's group
//! (true by default on most desktop distros); otherwise the caller falls back to TCP.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use surge_ping::{Client, Config, PingIdentifier, PingSequence, ICMP};

use super::{EchoReply, ReplyKind, PAYLOAD};

fn client() -> Option<&'static Client> {
    static C: OnceLock<Option<Client>> = OnceLock::new();
    C.get_or_init(|| {
        let cfg = Config::builder().kind(ICMP::V4).sock_type_hint(socket2::Type::DGRAM).build();
        Client::new(&cfg).ok()
    })
    .as_ref()
}

pub async fn echo(ip: Ipv4Addr, ttl: Option<u8>, timeout: Duration) -> Option<EchoReply> {
    if ttl.is_some() {
        // TTL-limited probes go through the system traceroute instead.
        return None;
    }
    let c = client()?;
    let mut p = c.pinger(IpAddr::V4(ip), PingIdentifier(rand::random())).await;
    p.timeout(timeout);
    let seq: u16 = rand::random();
    let t0 = Instant::now();
    match p.ping(PingSequence(seq), &[0x42u8; PAYLOAD]).await {
        Ok((_pkt, rtt)) => Some(EchoReply { from: ip, rtt_ms: rtt.as_secs_f64() * 1000.0, kind: ReplyKind::Echo }),
        Err(_) => {
            let _ = t0;
            None
        }
    }
}

/// Run the system traceroute (one probe per hop, numeric) and return each hop's address.
pub async fn traceroute_hops(dest: Ipv4Addr, max: u8, timeout: Duration) -> Option<Vec<Option<Ipv4Addr>>> {
    let wait = timeout.as_secs().max(1).to_string();
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new("traceroute")
            .args(["-n", "-q", "1", "-w", &wait, "-m", &max.to_string(), &dest.to_string()])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let hops = text
        .lines()
        .filter(|l| l.trim_start().chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(|l| l.split_whitespace().nth(1).and_then(|a| a.parse::<Ipv4Addr>().ok()))
        .collect::<Vec<_>>();
    if hops.is_empty() {
        None
    } else {
        Some(hops)
    }
}
