//! The monitoring loop. Runs in the Rust core (never the webview) so it keeps
//! going when the window is closed.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{broadcast, mpsc, watch};

use crate::netinfo::{self, Counters, LinkInfo, WifiInfo};
use crate::probe::{self, Method, Prober, SelfMeter};
use crate::settings::Settings;
use crate::speedtest;
use crate::store::{Profile, Store};
use crate::types::*;
use crate::verdict::{self, classify, EventChange, EventTracker, LayerTracker};

/// How long after waking before a lost connection counts as a drop.
pub const SETTLE_AFTER_WAKE_MS: i64 = 45_000;
/// Windows and macOS switch the network adapter off just before sleeping. A drop
/// or slow spell that began this close to the last check before sleep is that,
/// not a real fault, so it's thrown away rather than recorded.
pub const PRE_SLEEP_GRACE_MS: i64 = 30_000;

/// Live status pushed to the UI and tray on every cycle.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    pub ts: Ts,
    pub monitoring: bool,
    pub states: LayerStates,
    /// "ok" | "warn" | "bad" | "unknown": tray colour.
    pub level: String,
    /// One sentence for the tray tooltip / popover.
    pub sentence: String,
    pub open_event: Option<OpenEventInfo>,
    pub profile_id: i64,
    pub profile_label: String,
    pub ssid: Option<String>,
    pub wireless: bool,
    pub iface: String,
    pub gateway: Option<String>,
    pub provider_hop: Option<String>,
    pub provider_method: Option<String>,
    pub rssi_dbm: Option<i32>,
    pub rtt: HashMap<String, Option<f64>>,
    pub metered: bool,
    pub interval_secs: u64,
    pub next_speed_test: Option<Ts>,
    pub speed_test_running: bool,
    pub speed_test_note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenEventInfo {
    pub blame: Blame,
    pub label: String,
    pub start: Ts,
}

/// Something worth a desktop notification.
#[derive(Debug, Clone, Serialize)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

pub enum Command {
    RunSpeedTest,
    Rediscover,
}

#[derive(Clone)]
pub struct MonitorHandle {
    pub status: watch::Receiver<Status>,
    pub notices: broadcast::Sender<Notice>,
    pub cmd: mpsc::UnboundedSender<Command>,
    pub settings: Arc<RwLock<Settings>>,
    pub store: Store,
}

impl MonitorHandle {
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }
    pub fn update_settings(&self, s: Settings) {
        let _ = self.store.save_settings(&s);
        *self.settings.write().unwrap() = s;
    }
}

/// Start monitoring on the current tokio runtime.
pub fn start(store: Store) -> MonitorHandle {
    let settings = Arc::new(RwLock::new(store.settings()));
    let (status_tx, status_rx) = watch::channel(Status::default());
    let (notice_tx, _) = broadcast::channel(32);
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let handle = MonitorHandle { status: status_rx, notices: notice_tx.clone(), cmd: cmd_tx, settings: settings.clone(), store: store.clone() };
    let m = Monitor::new(store, settings, status_tx, notice_tx);
    tokio::spawn(m.run(cmd_rx));
    handle
}

struct Monitor {
    store: Store,
    settings: Arc<RwLock<Settings>>,
    status_tx: Arc<watch::Sender<Status>>,
    notices: broadcast::Sender<Notice>,
    meter: SelfMeter,
    prober: Prober,
    trackers: HashMap<Layer, LayerTracker>,
    events: EventTracker,
    open_event_id: Option<i64>,
    /// Current non-up run per layer: (state, since).
    runs: HashMap<Layer, (LayerState, Ts)>,
    profile: Option<Profile>,
    fingerprint: String,
    link: LinkInfo,
    wifi: Option<WifiInfo>,
    wifi_checked: Ts,
    provider_hop: Option<(Ipv4Addr, Method)>,
    gateway_method: Method,
    anchors: Vec<(Ipv4Addr, Method)>,
    dns_due: Ts,
    dns_fails: u32,
    dns_last: Option<f64>,
    counters: Counters,
    usage_minute: Ts,
    usage_acc: (i64, i64, i64),
    /// Recent whole-computer throughput, bits/s, for deferring speed tests.
    busy_bps: Arc<AtomicU64>,
    last_cycle: Option<Ts>,
    last_compact: Ts,
    /// After waking or starting, network adapters take a while to come back.
    /// Until this time, nothing counts as down.
    settle_until: Ts,
    speed: Arc<speedtest::Scheduler>,
}

impl Monitor {
    fn new(store: Store, settings: Arc<RwLock<Settings>>, status_tx: watch::Sender<Status>, notices: broadcast::Sender<Notice>) -> Self {
        let meter = SelfMeter::default();
        let busy = Arc::new(AtomicU64::new(0));
        let status_tx = Arc::new(status_tx);
        let speed = Arc::new(speedtest::Scheduler::new(store.clone(), settings.clone(), meter.clone(), busy.clone(), status_tx.clone()));
        Monitor {
            prober: Prober::new(meter.clone()),
            meter,
            store,
            settings,
            status_tx,
            notices,
            trackers: Layer::ALL.iter().map(|l| (*l, LayerTracker::new())).collect(),
            events: EventTracker::new(),
            open_event_id: None,
            runs: HashMap::new(),
            profile: None,
            fingerprint: String::new(),
            link: LinkInfo::default(),
            wifi: None,
            wifi_checked: 0,
            provider_hop: None,
            gateway_method: Method::Icmp,
            anchors: vec![],
            dns_due: 0,
            dns_fails: 0,
            dns_last: None,
            counters: Counters::new(),
            usage_minute: 0,
            usage_acc: (0, 0, 0),
            busy_bps: busy,
            last_cycle: None,
            last_compact: 0,
            settle_until: now_ms() + 15_000,
            speed,
        }
    }

    async fn run(mut self, mut cmd: mpsc::UnboundedReceiver<Command>) {
        let now = now_ms();
        let _ = self.store.close_dangling_events();
        if let Some(last) = self.store.last_sample_ts() {
            if now - last > 60_000 {
                let _ = self.store.insert_gap(&Gap { start: last, end: now, kind: "not_running".into() });
            }
        }
        self.counters.delta(); // prime
        let speed = self.speed.clone();
        tokio::spawn(async move { speed.run().await });

        loop {
            let interval = self.settings.read().unwrap().interval_ms();
            let started = std::time::Instant::now();
            self.cycle().await;
            let wait = Duration::from_millis(interval as u64).saturating_sub(started.elapsed());
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                c = cmd.recv() => match c {
                    Some(Command::RunSpeedTest) => { self.speed.trigger_manual(); }
                    Some(Command::Rediscover) => { self.fingerprint.clear(); }
                    None => break,
                }
            }
        }
        self.flush(now_ms());
    }

    async fn cycle(&mut self) {
        let now = now_ms();
        let settings = self.settings.read().unwrap().clone();
        let interval = settings.interval_ms();

        // --- Sleep / wake: a long gap between cycles is "not monitoring", never a drop.
        if let Some(last) = self.last_cycle {
            if now - last > (4 * interval).max(30_000) {
                self.flush_inner(last, Some(last - PRE_SLEEP_GRACE_MS));
                let _ = self.store.insert_gap(&Gap { start: last, end: now, kind: "asleep".into() });
                self.reset_trackers();
                self.fingerprint.clear(); // network may have changed while asleep
                self.settle_until = now + SETTLE_AFTER_WAKE_MS;
            }
        }
        self.last_cycle = Some(now);

        // --- Local link.
        self.link = tokio::task::spawn_blocking(netinfo::link_info).await.unwrap_or_default();
        let wifi_every = if cfg!(target_os = "macos") { 30_000 } else { interval };
        if self.link.wireless && now - self.wifi_checked >= wifi_every {
            self.wifi = tokio::task::spawn_blocking(netinfo::wifi_info).await.ok().flatten();
            self.wifi_checked = now;
        } else if !self.link.wireless {
            self.wifi = None;
        }

        // --- Network change -> new profile, rediscover the provider hop.
        if self.link.has_default {
            let ssid = self.wifi.as_ref().and_then(|w| w.ssid.clone());
            let fp = format!(
                "{}|{}",
                self.link.gateway_mac.clone().or_else(|| self.link.gateway.map(|g| g.to_string())).unwrap_or_default(),
                ssid.clone().unwrap_or_default()
            );
            if fp != self.fingerprint {
                self.flush(now);
                self.reset_trackers();
                self.fingerprint = fp.clone();
                self.profile = self.store.profile_for(&fp, ssid.as_deref(), self.link.gateway.map(|g| g.to_string()).as_deref(), now).ok();
                self.discover(&settings).await;
            }
        }
        let profile_id = self.profile.as_ref().map(|p| p.id).unwrap_or(0);

        // --- Probe every layer in parallel.
        let gw = self.link.gateway;
        let p = self.prober.clone();
        let gm = self.gateway_method;
        let router_f = async { match gw { Some(ip) => Some(p.probe(ip, gm).await), None => None } };
        let hop = self.provider_hop;
        let p2 = self.prober.clone();
        let provider_f = async { match hop { Some((ip, m)) => Some(p2.probe(ip, m).await), None => None } };
        let anchors = self.anchors.clone();
        let p3 = self.prober.clone();
        let internet_f = async {
            let fs = anchors.iter().map(|(ip, m)| p3.probe(*ip, *m));
            futures_util::future::join_all(fs).await
        };
        let dns_due = now >= self.dns_due;
        let dns_server = self.link.dns_servers.first().copied();
        let host = settings.dns_hostname.clone();
        let meter = self.meter.clone();
        let dns_f = async move { if dns_due { Some(probe::dns_check(dns_server, &host, &meter).await) } else { None } };
        let (router, provider, internet, dns) = tokio::join!(router_f, provider_f, internet_f, dns_f);

        let link_up = self.link.has_default && self.wifi.as_ref().is_none_or(|w| w.connected || !self.link.wireless);
        let mut rows = vec![];
        if let Some(r) = router {
            self.trackers.get_mut(&Layer::Router).unwrap().push(now, r);
            rows.push((Layer::Router, r));
        } else if !link_up {
            // No route at all: router unreachable from here, but that's the link's fault.
            self.trackers.get_mut(&Layer::Router).unwrap().push(now, None);
        }
        if let Some(r) = provider {
            self.trackers.get_mut(&Layer::Provider).unwrap().push(now, r);
            rows.push((Layer::Provider, r));
        }
        let inet = if anchors.is_empty() {
            if link_up { None } else { Some(None) }
        } else {
            // Internet is down only if all anchors fail; RTT is the best anchor.
            Some(internet.iter().flatten().copied().fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.min(b)))))
        };
        if let Some(r) = inet {
            self.trackers.get_mut(&Layer::Internet).unwrap().push(now, r);
            rows.push((Layer::Internet, r));
        }
        if let Some(d) = dns {
            self.dns_last = d;
            if d.is_some() {
                self.dns_fails = 0;
                self.dns_due = now + 30_000;
            } else {
                self.dns_fails += 1;
                self.dns_due = now + interval; // re-check quickly while failing
            }
            rows.push((Layer::Dns, d));
        }
        let _ = self.store.insert_samples(now, &rows, profile_id);

        // --- Layer states.
        let rssi = self.wifi.as_ref().and_then(|w| w.rssi_dbm);
        let router_t = &self.trackers[&Layer::Router];
        let mut s = LayerStates {
            wifi: if !link_up {
                LayerState::Down
            } else if self.link.wireless && rssi.is_some_and(|r| r < verdict::WEAK_RSSI_DBM) {
                LayerState::Degraded
            } else {
                LayerState::Up
            },
            router: if gw.is_some() || !link_up { router_t.state() } else { LayerState::Unknown },
            provider: if self.provider_hop.is_some() { self.trackers[&Layer::Provider].state() } else { LayerState::Unknown },
            internet: self.trackers[&Layer::Internet].state(),
            dns: if self.dns_fails >= 2 { LayerState::Down } else if self.dns_last.is_some() || self.dns_fails == 1 { LayerState::Up } else { LayerState::Unknown },
            rssi_dbm: rssi,
            router_loss: router_t.any_loss(),
            internet_rtt_ms: self.trackers[&Layer::Internet].recent_rtt(),
        };
        if !link_up {
            s.router = LayerState::Down;
            s.provider = if self.provider_hop.is_some() { LayerState::Down } else { LayerState::Unknown };
            s.internet = LayerState::Down;
        }

        // --- Verdict and events.
        // Just woken up: the adapter is still reconnecting, which isn't a real drop.
        let settling = now < self.settle_until;
        if settling {
            for l in Layer::ALL {
                if s.get(l) == LayerState::Down {
                    s.set(l, LayerState::Unknown);
                }
            }
        }
        let verdict = if settling { None } else { classify(&s) };
        let hint = verdict.and_then(|b| {
            let layer = match b {
                Blame::Router => Layer::Router,
                Blame::Provider => Layer::Provider,
                Blame::Upstream => Layer::Internet,
                _ => return None,
            };
            self.trackers[&layer].first_fail_ts()
        });
        for change in self.events.update(now, verdict, &s, hint) {
            self.apply_change(change, profile_id, &settings);
        }

        // --- Lanes.
        for layer in [Layer::Wifi, Layer::Router, Layer::Provider, Layer::Internet, Layer::Dns] {
            let st = s.get(layer);
            let start_at = if matches!(st, LayerState::Down) { self.trackers[&layer].first_fail_ts().unwrap_or(now) } else { now };
            self.track_run(layer, st, start_at, now, profile_id);
        }

        // --- Usage.
        let (rx, tx) = self.counters.delta();
        let secs = (interval as f64 / 1000.0).max(1.0);
        self.busy_bps.store(((rx + tx) as f64 * 8.0 / secs) as u64, Ordering::Relaxed);
        let minute = now / 60_000 * 60_000;
        if self.usage_minute != minute {
            self.flush_usage();
            self.usage_minute = minute;
        }
        self.usage_acc.0 += rx as i64;
        self.usage_acc.1 += tx as i64;
        self.usage_acc.2 += self.meter.take();

        if now - self.last_compact > 3_600_000 {
            let _ = self.store.compact(now);
            self.last_compact = now;
        }

        self.publish(now, &s, &settings, profile_id);
    }

    fn apply_change(&mut self, change: EventChange, profile_id: i64, settings: &Settings) {
        match change {
            EventChange::Opened { blame, start, states } => {
                self.open_event_id = self.store.open_event(start, blame, &states, profile_id).ok();
            }
            EventChange::Closed { blame, start, end, states } => {
                if let Some(id) = self.open_event_id.take() {
                    let _ = self.store.close_event(id, end, &states);
                }
                if settings.notifications && end - start >= verdict::NOTIFY_MIN_MS {
                    let _ = self.notices.send(notice_for(blame, start, end, &states, &settings.provider()));
                }
            }
        }
    }

    fn track_run(&mut self, layer: Layer, st: LayerState, start_at: Ts, now: Ts, profile_id: i64) {
        let cur = self.runs.get(&layer).copied();
        match cur {
            Some((prev, since)) if prev == st => {
                let _ = since;
            }
            Some((prev, since)) => {
                // Close the previous run. A down run's true start was backdated.
                let boundary = if st == LayerState::Down { start_at.clamp(since, now) } else { now };
                if prev != LayerState::Up {
                    let _ = self.store.insert_span(&Span { layer, start: since, end: boundary, state: prev }, profile_id);
                }
                let since = boundary;
                self.runs.insert(layer, (st, since));
            }
            None => {
                self.runs.insert(layer, (st, start_at));
            }
        }
    }

    /// Close open spans and events (sleep, network change, shutdown).
    fn flush(&mut self, at: Ts) {
        self.flush_inner(at, None);
    }

    /// Like `flush`, but anything that started at or after `discard_from` is
    /// dropped instead of saved (used just before sleep, see PRE_SLEEP_GRACE_MS).
    fn flush_inner(&mut self, at: Ts, discard_from: Option<Ts>) {
        let profile_id = self.profile.as_ref().map(|p| p.id).unwrap_or(0);
        let fake = |start: Ts| discard_from.is_some_and(|d| start >= d);
        if let Some(EventChange::Closed { start, end, states, .. }) = self.events.flush(at) {
            if let Some(id) = self.open_event_id.take() {
                let _ = if fake(start) { self.store.discard_event(id) } else { self.store.close_event(id, end, &states) };
            }
        }
        for (layer, (st, since)) in self.runs.drain() {
            if st != LayerState::Up && !fake(since) {
                let _ = self.store.insert_span(&Span { layer, start: since, end: at, state: st }, profile_id);
            }
        }
        self.flush_usage();
    }

    fn flush_usage(&mut self) {
        let (rx, tx, me) = std::mem::take(&mut self.usage_acc);
        if self.usage_minute > 0 && (rx > 0 || tx > 0 || me > 0) {
            let _ = self.store.add_usage(self.usage_minute, rx, tx, me);
        }
    }

    fn reset_trackers(&mut self) {
        for t in self.trackers.values_mut() {
            t.reset();
        }
        self.dns_fails = 0;
        self.dns_due = 0;
    }

    /// Choose probe methods and find the provider hop (startup and network change).
    async fn discover(&mut self, settings: &Settings) {
        if let Some(gw) = self.link.gateway {
            self.gateway_method = self.prober.choose_method(gw, &[80, 443, 53]).await.unwrap_or(Method::Icmp);
        }
        let mut anchors = vec![];
        for a in &settings.anchors {
            if let Ok(ip) = a.parse::<Ipv4Addr>() {
                let m = self.prober.choose_method(ip, &[443, 53]).await.unwrap_or(Method::Icmp);
                anchors.push((ip, m));
            }
        }
        self.anchors = anchors;
        let dest = self.anchors.first().map(|a| a.0).unwrap_or(Ipv4Addr::new(1, 1, 1, 1));
        self.provider_hop = None;
        if let Some(hop) = self.prober.discover_provider_hop(dest, self.link.gateway).await {
            if let Some(m) = self.prober.choose_method(hop, &[]).await {
                self.provider_hop = Some((hop, m));
            }
        }
        if self.provider_hop.is_none() {
            // Fall back to the provider's own DNS resolver if it is public.
            for d in &self.link.dns_servers {
                if let IpAddr::V4(v4) = d {
                    if probe::is_provider_side(*v4) && !settings.anchors.contains(&v4.to_string()) {
                        if let Some(m) = self.prober.choose_method(*v4, &[53]).await {
                            self.provider_hop = Some((*v4, m));
                            break;
                        }
                    }
                }
            }
        }
        log::info!("gateway {:?} ({:?}), provider hop {:?}, anchors {:?}", self.link.gateway, self.gateway_method, self.provider_hop, self.anchors);
    }

    fn publish(&self, now: Ts, s: &LayerStates, settings: &Settings, profile_id: i64) {
        let provider = settings.provider();
        let open = self.events.open.as_ref().filter(|o| o.cleared_at.is_none());
        let (level, sentence) = match open {
            Some(o) => {
                let dur = verdict::fmt_duration(now - o.start);
                let sentence = match o.blame {
                    Blame::Wifi => format!("Your Wi-Fi is down ({dur} so far)."),
                    Blame::WifiWeak => format!("Your Wi-Fi signal is weak ({dur} so far)."),
                    Blame::Router => format!("Your router isn\u{2019}t responding ({dur} so far)."),
                    Blame::Provider => format!("Your router is fine, but {provider}\u{2019}s line is down ({dur} so far)."),
                    Blame::Upstream => format!("{} network can\u{2019}t reach the internet ({dur} so far).", verdict::possessive(&provider)),
                    Blame::Dns => "Websites aren\u{2019}t loading: name lookups are failing.".into(),
                    Blame::Slow(_) => "Your connection is slow right now.".into(),
                };
                (o.blame.severity().to_string(), sentence)
            }
            None if s.internet == LayerState::Unknown => ("unknown".into(), "Culprit is starting up\u{2026}".into()),
            None => ("ok".into(), "Your connection is working.".into()),
        };
        let mut rtt = HashMap::new();
        for l in [Layer::Router, Layer::Provider, Layer::Internet] {
            rtt.insert(l.as_str().to_string(), self.trackers[&l].recent_rtt());
        }
        rtt.insert("dns".into(), self.dns_last);
        let prev = self.status_tx.borrow().clone();
        let status = Status {
            ts: now,
            monitoring: true,
            states: *s,
            level,
            sentence,
            open_event: open.map(|o| OpenEventInfo { blame: o.blame, label: o.blame.label().into(), start: o.start }),
            profile_id,
            profile_label: self.profile.as_ref().map(|p| p.label.clone()).unwrap_or_default(),
            ssid: self.wifi.as_ref().and_then(|w| w.ssid.clone()),
            wireless: self.link.wireless,
            iface: self.link.iface_name.clone(),
            gateway: self.link.gateway.map(|g| g.to_string()),
            provider_hop: self.provider_hop.map(|h| h.0.to_string()),
            provider_method: self.provider_hop.map(|h| match h.1 {
                Method::Icmp => "ping".to_string(),
                Method::Tcp(p) => format!("tcp/{p}"),
            }),
            rssi_dbm: s.rssi_dbm,
            rtt,
            metered: prev.metered,
            interval_secs: settings.interval_secs,
            next_speed_test: prev.next_speed_test,
            speed_test_running: prev.speed_test_running,
            speed_test_note: prev.speed_test_note,
        };
        self.status_tx.send_replace(status);
    }
}

fn notice_for(blame: Blame, start: Ts, end: Ts, states: &LayerStates, provider: &str) -> Notice {
    let at = crate::report::hhmm(start);
    let dur = verdict::fmt_duration(end - start);
    let (title, body) = match blame {
        Blame::Provider | Blame::Upstream => (format!("{provider} connection dropped"), format!("Your provider connection dropped at {at} ({dur}). Your router stayed up.")),
        Blame::Wifi => ("Wi-Fi dropped".to_string(), format!("This computer lost Wi-Fi at {at} ({dur}).")),
        Blame::WifiWeak => ("Weak Wi-Fi".to_string(), format!("Weak Wi-Fi signal caused problems at {at} ({dur}).")),
        Blame::Router => ("Router stopped responding".to_string(), format!("Your router stopped responding at {at} ({dur}).")),
        Blame::Dns => ("Name lookups failed".to_string(), format!("Websites failed to load from {at} ({dur}) because DNS was failing.")),
        Blame::Slow(_) => ("Slow connection".to_string(), verdict::describe(blame, end - start, states, provider)),
    };
    Notice { title, body }
}
