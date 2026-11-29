//! Size-capped speed tests behind a swappable backend, plus the scheduler that
//! respects data mode, metered connections and a busy user.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use futures_util::StreamExt;
use rand::Rng;

use crate::monitor::Status;
use crate::probe::SelfMeter;
use crate::settings::{DataMode, Settings};
use crate::store::Store;
use crate::types::*;

#[derive(Debug, Clone)]
pub struct SpeedResult {
    pub down_mbps: f64,
    pub up_mbps: f64,
    pub latency_ms: f64,
    pub bytes_used: i64,
    pub capped: bool,
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A speed test service. Swap implementations without touching the scheduler.
pub trait SpeedBackend: Send + Sync {
    fn name(&self) -> &'static str;
    /// Run a test that uses at most `byte_cap` bytes in total.
    fn run<'a>(&'a self, byte_cap: u64, meter: &'a SelfMeter) -> BoxFut<'a, Result<SpeedResult, String>>;
}

/// Cloudflare's public speed test endpoints (the ones speed.cloudflare.com uses).
/// NOTE: check Cloudflare's terms before shipping; M-Lab NDT7 is the documented
/// alternative (results are published as open data, which must be disclosed).
pub struct Cloudflare {
    client: reqwest::Client,
}

const DOWN_TIME_CAP: Duration = Duration::from_secs(12);
const UP_TIME_CAP: Duration = Duration::from_secs(10);
const STREAMS: usize = 4;
/// Approximate HTTP/TLS overhead per request.
const REQ_OVERHEAD: i64 = 6_000;

impl Default for Cloudflare {
    fn default() -> Self {
        Self::new()
    }
}

impl Cloudflare {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Culprit/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("http client");
        Cloudflare { client }
    }

    async fn latency(&self, meter: &SelfMeter) -> f64 {
        let mut v = vec![];
        for _ in 0..5 {
            let t = Instant::now();
            if let Ok(r) = self.client.get("https://speed.cloudflare.com/__down?bytes=0").send().await {
                let _ = r.bytes().await;
                v.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            meter.add(REQ_OVERHEAD / 4);
        }
        // The first request includes the TLS handshake; the minimum is the fair figure.
        v.into_iter().fold(f64::NAN, f64::min)
    }

    async fn download(&self, bytes: u64, meter: &SelfMeter) -> (f64, i64, bool) {
        let per = (bytes / STREAMS as u64).max(1);
        let total = Arc::new(AtomicI64::new(0));
        let deadline = Instant::now() + DOWN_TIME_CAP;
        let t0 = Instant::now();
        let futs = (0..STREAMS).map(|_| {
            let total = total.clone();
            let url = format!("https://speed.cloudflare.com/__down?bytes={per}");
            async move {
                let Ok(resp) = self.client.get(url).send().await else { return };
                let mut stream = resp.bytes_stream();
                while let Ok(Some(Ok(chunk))) = tokio::time::timeout_at(deadline.into(), stream.next()).await {
                    total.fetch_add(chunk.len() as i64, Ordering::Relaxed);
                }
            }
        });
        futures_util::future::join_all(futs).await;
        let secs = t0.elapsed().as_secs_f64().max(0.001);
        let got = total.load(Ordering::Relaxed);
        meter.add(got + REQ_OVERHEAD * STREAMS as i64);
        let hit_time_cap = Instant::now() >= deadline;
        // Byte cap reached in under ~4 s: TCP may not have ramped up, so it's an estimate.
        let capped = !hit_time_cap && secs < 4.0;
        (got as f64 * 8.0 / secs / 1e6, got, capped)
    }

    async fn upload(&self, bytes: u64, meter: &SelfMeter) -> (f64, i64) {
        let per = (bytes / STREAMS as u64).max(1) as usize;
        let sent = Arc::new(AtomicI64::new(0));
        let t0 = Instant::now();
        let futs = (0..STREAMS).map(|_| {
            let sent = sent.clone();
            async move {
                const CHUNK: usize = 64 * 1024;
                let n = per.div_ceil(CHUNK);
                let s2 = sent.clone();
                let body = futures_util::stream::iter((0..n).map(move |i| {
                    let len = if i + 1 == n { per - i * CHUNK } else { CHUNK };
                    s2.fetch_add(len as i64, Ordering::Relaxed);
                    Ok::<_, std::io::Error>(bytes::Bytes::from(vec![0x5au8; len]))
                }));
                let req = self
                    .client
                    .post("https://speed.cloudflare.com/__up")
                    .header("content-type", "application/octet-stream")
                    .header("content-length", per.to_string())
                    .body(reqwest::Body::wrap_stream(body))
                    .send();
                let _ = tokio::time::timeout(UP_TIME_CAP, req).await;
            }
        });
        futures_util::future::join_all(futs).await;
        let secs = t0.elapsed().as_secs_f64().max(0.001);
        let got = sent.load(Ordering::Relaxed);
        meter.add(got + REQ_OVERHEAD * STREAMS as i64);
        (got as f64 * 8.0 / secs / 1e6, got)
    }
}

impl SpeedBackend for Cloudflare {
    fn name(&self) -> &'static str {
        "cloudflare"
    }

    fn run<'a>(&'a self, byte_cap: u64, meter: &'a SelfMeter) -> BoxFut<'a, Result<SpeedResult, String>> {
        Box::pin(async move {
            let latency = self.latency(meter).await;
            if !latency.is_finite() {
                return Err("Couldn\u{2019}t reach the speed test server.".into());
            }
            // 80% of the budget for download, 20% for upload.
            let (down, dbytes, capped) = self.download(byte_cap * 4 / 5, meter).await;
            let (up, ubytes) = self.upload(byte_cap / 5, meter).await;
            if dbytes == 0 {
                return Err("The download part of the test failed.".into());
            }
            Ok(SpeedResult { down_mbps: down, up_mbps: up, latency_ms: latency, bytes_used: dbytes + ubytes + REQ_OVERHEAD * 10, capped })
        })
    }
}

// ---------------------------------------------------------------------------
// Scheduler
// ---------------------------------------------------------------------------

pub struct Scheduler {
    store: Store,
    settings: Arc<RwLock<Settings>>,
    meter: SelfMeter,
    busy_bps: Arc<AtomicU64>,
    status: Arc<tokio::sync::watch::Sender<Status>>,
    backend: Box<dyn SpeedBackend>,
    manual: tokio::sync::Notify,
    running: AtomicBool,
}

impl Scheduler {
    pub fn new(
        store: Store,
        settings: Arc<RwLock<Settings>>,
        meter: SelfMeter,
        busy_bps: Arc<AtomicU64>,
        status: Arc<tokio::sync::watch::Sender<Status>>,
    ) -> Self {
        Scheduler { store, settings, meter, busy_bps, status, backend: Box::new(Cloudflare::new()), manual: tokio::sync::Notify::new(), running: AtomicBool::new(false) }
    }

    pub fn trigger_manual(&self) {
        self.manual.notify_one();
    }

    /// When the last test on this network ran, so a window isn't tested twice
    /// (including across restarts).
    fn last_test_ts(&self) -> Option<Ts> {
        self.store.last_speed_test(self.status.borrow().profile_id).map(|t| t.ts)
    }

    fn set_status(&self, next: Option<Ts>, running: bool, note: Option<String>, metered: bool) {
        self.status.send_modify(|s| {
            s.next_speed_test = next;
            s.speed_test_running = running;
            s.speed_test_note = note;
            s.metered = metered;
        });
    }

    pub async fn run(self: Arc<Self>) {
        let mut next = None;
        let mut defers = 0;
        loop {
            let settings = self.settings.read().unwrap().clone();
            let metered = tokio::task::spawn_blocking(crate::netinfo::is_metered).await.unwrap_or(false);
            let now = now_ms();
            if settings.data_mode == DataMode::Off || !settings.onboarded {
                next = None;
            } else if next.is_none_or(|n| n < now - 3_600_000) {
                next = Some(next_slot(now, self.last_test_ts(), settings.data_mode, &mut rand::rng()));
            }
            let note = if settings.data_mode == DataMode::Off {
                Some("Speed tests are off".to_string())
            } else if metered {
                Some("Paused on a metered connection".to_string())
            } else {
                None
            };
            if !self.running.load(Ordering::Relaxed) {
                self.set_status(next, false, note.clone(), metered);
            }

            let wait = next.map(|n| (n - now).max(0) as u64).unwrap_or(600_000).min(60_000);
            let manual = tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(wait)) => false,
                _ = self.manual.notified() => true,
            };
            let now = now_ms();
            let due = next.is_some_and(|n| now >= n);
            if !manual && !due {
                continue;
            }
            if !manual {
                if metered {
                    next = Some(next_slot(now + 60_000, self.last_test_ts(), settings.data_mode, &mut rand::rng()));
                    continue;
                }
                // Defer while the user is busy (> 30% of the last measured speed).
                let last = self.store.last_speed_test(self.status.borrow().profile_id).map(|t| t.down_mbps).unwrap_or(0.0);
                let busy_mbps = self.busy_bps.load(Ordering::Relaxed) as f64 / 1e6;
                if last > 0.0 && busy_mbps > last * 0.3 && defers < 6 {
                    defers += 1;
                    next = Some(now + 10 * 60_000);
                    self.set_status(next, false, Some("Waiting until you\u{2019}re less busy".into()), metered);
                    continue;
                }
            }
            defers = 0;
            let cap = if settings.data_mode == DataMode::Off { DataMode::Light.byte_cap() } else { settings.data_mode.byte_cap() };
            self.running.store(true, Ordering::Relaxed);
            self.set_status(next, true, Some("Running a speed test\u{2026}".into()), metered);
            let res = self.backend.run(cap, &self.meter).await;
            self.running.store(false, Ordering::Relaxed);
            let profile_id = self.status.borrow().profile_id;
            let note = match res {
                Ok(r) => {
                    let _ = self.store.insert_speed_test(&SpeedTest {
                        id: 0,
                        ts: now_ms(),
                        down_mbps: r.down_mbps,
                        up_mbps: r.up_mbps,
                        latency_ms: r.latency_ms,
                        bytes_used: r.bytes_used,
                        capped: r.capped,
                        backend: self.backend.name().into(),
                        trigger: if manual { "manual".into() } else { "scheduled".into() },
                        profile_id,
                    });
                    None
                }
                Err(e) => Some(e),
            };
            // Any test (scheduled or manual) counts for its window, so the next
            // one waits for a later window.
            next = Some(next_slot(now_ms() + 60_000, self.last_test_ts(), settings.data_mode, &mut rand::rng()));
            self.set_status(next, false, note, metered);
        }
    }
}

/// Daily windows (local hours) for scheduled tests. Always includes the evening peak.
fn windows_for(mode: DataMode) -> &'static [(u32, u32)] {
    match mode {
        DataMode::Standard => &[(8, 12), (12, 17), (19, 22), (22, 24)],
        DataMode::Light => &[(10, 16), (19, 22)],
        DataMode::Off => &[],
    }
}

/// The next randomised test time after `after`, skipping the window that
/// `last_test` already ran in. Each window gets at most one test.
pub fn next_slot(after: Ts, last_test: Option<Ts>, mode: DataMode, rng: &mut impl Rng) -> Ts {
    let wins = windows_for(mode);
    if wins.is_empty() {
        return i64::MAX;
    }
    let base = Local.timestamp_millis_opt(after).single().unwrap_or_else(Local::now);
    let day0 = base.date_naive().and_hms_opt(0, 0, 0).unwrap();
    for day in 0..3 {
        for (a, b) in wins {
            let start = day0 + chrono::Duration::days(day) + chrono::Duration::hours(*a as i64);
            let end = day0 + chrono::Duration::days(day) + chrono::Duration::hours(*b as i64);
            let (Some(start), Some(end)) = (Local.from_local_datetime(&start).earliest(), Local.from_local_datetime(&end).earliest()) else { continue };
            let (s, e) = (start.timestamp_millis(), end.timestamp_millis());
            if e <= after || last_test.is_some_and(|l| l >= s && l < e) {
                continue;
            }
            let lo = s.max(after);
            let t = rng.random_range(lo..e.max(lo + 1));
            return t;
        }
    }
    after + 6 * 3_600_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn slots_fall_in_windows() {
        let mut rng = rand::rng();
        let now = now_ms();
        for _ in 0..200 {
            let t = next_slot(now, None, DataMode::Standard, &mut rng);
            assert!(t >= now && t < now + 2 * 86_400_000);
            let h = Local.timestamp_millis_opt(t).unwrap().hour();
            assert!((8..24).contains(&h), "hour {h}");
        }
        assert_eq!(next_slot(now, None, DataMode::Off, &mut rng), i64::MAX);
    }

    fn at(h: u32, m: u32) -> Ts {
        let d = Local::now().date_naive().and_hms_opt(h, m, 0).unwrap();
        Local.from_local_datetime(&d).earliest().unwrap().timestamp_millis()
    }

    #[test]
    fn one_test_per_window() {
        let mut rng = rand::rng();
        // A test at 23:54 must not schedule another before midnight.
        for _ in 0..200 {
            let t = next_slot(at(23, 55), Some(at(23, 54)), DataMode::Standard, &mut rng);
            assert!(t >= at(23, 59) + 60_000, "rescheduled in the same window");
        }
        // A test at 11:48 moves the next one into the 12–17 window.
        for _ in 0..200 {
            let t = next_slot(at(11, 49), Some(at(11, 48)), DataMode::Standard, &mut rng);
            assert!(t >= at(12, 0) && t < at(16, 59) + 60_000);
        }
        // A test from yesterday doesn't block today's window.
        let t = next_slot(at(9, 0), Some(at(9, 0) - 86_400_000), DataMode::Standard, &mut rng);
        assert!(t >= at(9, 0) && t < at(12, 0));
    }
}
