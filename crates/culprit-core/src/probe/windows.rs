//! Windows ICMP via IcmpSendEcho: works without admin rights.

use std::net::Ipv4Addr;
use std::time::Duration;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY, IP_OPTION_INFORMATION,
};

use super::{EchoReply, ReplyKind, PAYLOAD};

const IP_SUCCESS: u32 = 0;
const IP_TTL_EXPIRED_TRANSIT: u32 = 11013;
const IP_TTL_EXPIRED_REASSEM: u32 = 11014;

pub async fn echo(ip: Ipv4Addr, ttl: Option<u8>, timeout: Duration) -> Option<EchoReply> {
    tokio::task::spawn_blocking(move || echo_blocking(ip, ttl, timeout)).await.ok().flatten()
}

fn echo_blocking(ip: Ipv4Addr, ttl: Option<u8>, timeout: Duration) -> Option<EchoReply> {
    unsafe {
        let h = IcmpCreateFile();
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return None;
        }
        let payload = [0x42u8; PAYLOAD];
        // Reply buffer: one reply + payload + 8 bytes for an ICMP error + slack.
        let mut buf = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + PAYLOAD + 8 + 64];
        let mut opts = IP_OPTION_INFORMATION {
            Ttl: ttl.unwrap_or(128),
            Tos: 0,
            Flags: 0,
            OptionsSize: 0,
            OptionsData: std::ptr::null_mut(),
        };
        let dest = u32::from_ne_bytes(ip.octets());
        let t0 = std::time::Instant::now();
        let n = IcmpSendEcho(
            h,
            dest,
            payload.as_ptr() as *const _,
            PAYLOAD as u16,
            &mut opts,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            timeout.as_millis() as u32,
        );
        let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
        IcmpCloseHandle(h);
        // Time-exceeded replies can arrive with n == 0, so look at the buffer either way.
        let reply = &*(buf.as_ptr() as *const ICMP_ECHO_REPLY);
        let from = Ipv4Addr::from(reply.Address.to_ne_bytes());
        if from.is_unspecified() {
            return None;
        }
        let kind = match reply.Status {
            IP_SUCCESS if n > 0 => ReplyKind::Echo,
            IP_TTL_EXPIRED_TRANSIT | IP_TTL_EXPIRED_REASSEM => ReplyKind::TtlExpired,
            _ => return None,
        };
        // RoundTripTime is whole milliseconds; use our own timer for sub-ms precision on the LAN.
        let rtt = if reply.RoundTripTime == 0 { elapsed.min(1.0) } else { reply.RoundTripTime as f64 };
        Some(EchoReply { from, rtt_ms: rtt, kind })
    }
}

/// Windows has no traceroute binary we want to depend on; the caller does TTL probes itself.
pub async fn traceroute_hops(_dest: Ipv4Addr, _max: u8, _timeout: Duration) -> Option<Vec<Option<Ipv4Addr>>> {
    None
}
