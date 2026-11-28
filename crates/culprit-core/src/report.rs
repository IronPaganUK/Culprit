//! Builds everything the Overview screen and the complaint pack show, including
//! the plain-English sentences. The UI only renders this.

use chrono::{Local, TimeZone};
use serde::Serialize;

use crate::monitor::Status;
use crate::settings::Settings;
use crate::store::Store;
use crate::types::*;
use crate::verdict::{self, fmt_duration, possessive};

/// "BT\u{2019}s" or "your provider\u{2019}s", for use mid-sentence.
fn poss(provider: &str) -> String {
    possessive(provider).replace("Your provider\u{2019}s", "your provider\u{2019}s")
}

pub fn hhmm(ts: Ts) -> String {
    Local.timestamp_millis_opt(ts).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}

pub fn day_hhmm(ts: Ts) -> String {
    Local.timestamp_millis_opt(ts).single().map(|d| d.format("%a %-d %b, %H:%M").to_string()).unwrap_or_default()
}

pub fn date(ts: Ts) -> String {
    Local.timestamp_millis_opt(ts).single().map(|d| d.format("%-d %B %Y").to_string()).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub from: Ts,
    pub to: Ts,
    pub range_label: String,
    pub provider: String,
    pub headline: String,
    pub support: String,
    pub path: Vec<PathNode>,
    pub breaks: Vec<PathBreak>,
    pub lanes: Vec<Lane>,
    pub gaps: Vec<Gap>,
    pub events: Vec<EventRow>,
    pub usage: Usage,
    pub speed: SpeedSummary,
    pub has_data: bool,
    /// When Culprit first started recording (None for demo data).
    pub watching_since: Option<Ts>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathNode {
    pub name: String,
    pub detail: String,
    /// "ok" | "warn" | "bad" | "unknown"
    pub level: String,
    /// One or two plain sentences shown on hover.
    pub explain: String,
    /// What happened earlier, e.g. "1 drop since 18:14". Shown small, under the detail.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathBreak {
    /// Index of the link: 0 = computer-Wi-Fi ... 3 = provider-internet.
    pub link: usize,
    pub caption: String,
    pub level: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lane {
    pub key: String,
    pub label: String,
    pub summary: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Segment {
    pub start: Ts,
    pub end: Ts,
    /// "warn" | "bad" | "unknown"
    pub level: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub id: i64,
    pub start: Ts,
    pub end: Option<Ts>,
    pub duration_ms: i64,
    pub time: String,
    pub when: String,
    pub what: String,
    pub sentence: String,
    pub fault: String,
    pub level: String,
    pub provider: bool,
    pub outage: bool,
    pub states: LayerStates,
}

#[derive(Debug, Clone, Serialize)]
pub struct Usage {
    pub bucket_ms: i64,
    /// (ts, down Mbps, up Mbps)
    pub buckets: Vec<(Ts, f64, f64)>,
    pub self_bytes: i64,
    pub self_today: i64,
    pub caption: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpeedSummary {
    pub guaranteed: f64,
    pub tests: Vec<SpeedTest>,
    pub below: usize,
    pub caption: String,
    pub median_down: Option<f64>,
    /// Every test in the last 30 days, oldest first (the Speed tab shows them all).
    pub history: Vec<SpeedTest>,
}

pub fn range_label(from: Ts, to: Ts) -> &'static str {
    match (to - from) / 3_600_000 {
        0..=1 => "in the last hour",
        2..=25 => "today",
        26..=170 => "in the last 7 days",
        171..=340 => "in the last 14 days",
        _ => "in the last 30 days",
    }
}

fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

pub fn event_rows(events: &[Event], provider: &str, now: Ts) -> Vec<EventRow> {
    events
        .iter()
        .map(|e| {
            let d = e.duration_ms(now);
            EventRow {
                id: e.id,
                start: e.start,
                end: e.end,
                duration_ms: d,
                time: hhmm(e.start),
                when: day_hhmm(e.start),
                what: verdict::short_description(e.blame, &e.states, provider),
                sentence: verdict::describe(e.blame, d, &e.states, provider),
                fault: if e.blame == Blame::Wifi && e.states.rssi_dbm.is_none() { "Your cable".into() } else { e.blame.label().into() },
                level: e.blame.severity().into(),
                provider: e.blame.is_provider(),
                outage: e.blame.is_outage(),
                states: e.states,
            }
        })
        .collect()
}

/// Shortest span the charts zoom in to while history is short.
const MIN_VIEW_MS: i64 = 15 * 60_000;

pub fn build(store: &Store, settings: &Settings, status: &Status, range_from: Ts, to: Ts) -> Overview {
    let now = to;
    // While Culprit has only been running for part of the range, zoom every
    // chart to the time it has actually been watching (at least 15 minutes),
    // instead of drawing a sliver at the right-hand edge of an empty range.
    let first_sample = store.first_sample_ts();
    let from = match first_sample {
        Some(first) if first > range_from => range_from.max(first.min(to - MIN_VIEW_MS)),
        _ => range_from,
    };
    let profile = if status.profile_id > 0 { status.profile_id } else { store.home_profile_id() };
    let provider = settings.provider();
    let prov_cap = if settings.provider_name.trim().is_empty() { "Your provider".to_string() } else { provider.clone() };
    let events = store.events(from, to, profile).unwrap_or_default();
    let spans = store.spans(from, to, profile).unwrap_or_default();
    let mut gaps = store.gaps(from, to).unwrap_or_default();
    // Before Culprit first ran there is no data: show it as not monitoring, never as "working".
    match first_sample {
        Some(first) if first > from => gaps.insert(0, Gap { start: from, end: first.min(to), kind: "not_running".into() }),
        // No samples but there is history (demo data, or imported): nothing to grey out.
        None if !status.monitoring || !events.is_empty() => {}
        None => gaps.insert(0, Gap { start: from, end: status.ts.max(from), kind: "not_running".into() }),
        _ => {}
    }
    let has_data = store.last_sample_ts().is_some() || !events.is_empty();
    // Don't claim a whole day of good news after a few minutes of watching.
    let label = match first_sample {
        Some(first) if first > range_from + 600_000 || (first > range_from && to - first < 3_600_000) => format!("since {}", if to - first > 86_400_000 { day_hhmm(first) } else { hhmm(first) }),
        _ => range_label(from, to).to_string(),
    };
    let label = label.as_str();

    let prov_drops: Vec<&Event> = events.iter().filter(|e| e.blame.is_provider() && e.blame.is_outage()).collect();
    let wifi_drops: Vec<&Event> = events.iter().filter(|e| matches!(e.blame, Blame::Wifi)).collect();
    let wifi_weak: Vec<&Event> = events.iter().filter(|e| matches!(e.blame, Blame::WifiWeak | Blame::Slow(Layer::Wifi))).collect();
    let router_drops: Vec<&Event> = events.iter().filter(|e| matches!(e.blame, Blame::Router)).collect();
    let dns_fails: Vec<&Event> = events.iter().filter(|e| matches!(e.blame, Blame::Dns)).collect();
    let slow: Vec<&Event> = events.iter().filter(|e| matches!(e.blame, Blame::Slow(_))).collect();
    let longest = |v: &[&Event]| v.iter().max_by_key(|e| e.duration_ms(now)).map(|e| (e.duration_ms(now), e.start));
    let total = |v: &[&Event]| v.iter().map(|e| e.duration_ms(now)).sum::<i64>();

    // ----- Headline and supporting sentence -----
    let (headline, support) = if !has_data {
        (
            "Culprit is watching your connection.".to_string(),
            format!("It checks your Wi-Fi, router, {provider} and the internet every {} seconds. Problems will appear here as they happen.", settings.interval_secs),
        )
    } else if !prov_drops.is_empty() {
        let n = prov_drops.len();
        let local_ok = prov_drops.iter().all(|e| e.states.wifi != LayerState::Down && e.states.router != LayerState::Down);
        let (ld, lt) = longest(&prov_drops).unwrap();
        let each = if n == 1 { "the whole time" } else { "each time" };
        let mut s = if local_ok {
            format!("Your Wi-Fi and router stayed up {each}, so the fault is on {} side.", poss(&provider))
        } else {
            format!("The fault was beyond your router, on {} side.", poss(&provider))
        };
        if n == 1 {
            s.push_str(&format!(" It lasted {}, from {}.", fmt_duration(ld), hhmm(lt)));
        } else {
            s.push_str(&format!(" The longest drop was {}, at {}.", fmt_duration(ld), hhmm(lt)));
        }
        if !wifi_drops.is_empty() || !wifi_weak.is_empty() {
            s.push_str(&format!(" Separately, your own Wi-Fi had {}.", plural(wifi_drops.len() + wifi_weak.len(), "problem", "problems")));
        }
        (format!("Your broadband dropped {} {label}.", times(n)), s)
    } else if !router_drops.is_empty() {
        let (ld, lt) = longest(&router_drops).unwrap();
        (
            format!("Your router stopped responding {} {label}.", times(router_drops.len())),
            format!("The problem is inside your home, not on {} line. The longest was {}, at {}. Restarting or moving the router may help.", poss(&provider), fmt_duration(ld), hhmm(lt)),
        )
    } else if !wifi_drops.is_empty() || !wifi_weak.is_empty() {
        let n = wifi_drops.len() + wifi_weak.len();
        let all: Vec<&Event> = wifi_drops.iter().chain(wifi_weak.iter()).copied().collect();
        let (ld, lt) = longest(&all).unwrap();
        let weakest = all.iter().filter_map(|e| e.states.rssi_dbm).min();
        let mut s = format!("Your router and {} line stayed up, so this is between this computer and your router. The longest was {}, at {}.", poss(&provider), fmt_duration(ld), hhmm(lt));
        if weakest.is_some_and(|r| r < verdict::WEAK_RSSI_DBM) {
            s.push_str(" The signal was weak, so moving closer to the router or adding a mesh node may help.");
        }
        let what = if status.wireless || !status.monitoring { "Your Wi-Fi had problems" } else { "Your cable connection dropped" };
        (format!("{what} {} {label}.", times(n)), s)
    } else if !dns_fails.is_empty() {
        (
            format!("Websites failed to load {} {label}.", times(dns_fails.len())),
            "Your connection stayed up, but name lookups (DNS) failed. Switching to a different DNS service may help.".into(),
        )
    } else if !slow.is_empty() {
        (
            format!("Your connection was slow {} {label}, but it never dropped.", times(slow.len())),
            format!("The slowest spell lasted {}. Slowness in the evening usually means congestion on {} network.", fmt_duration(longest(&slow).unwrap().0), poss(&provider)),
        )
    } else {
        (
            format!("No drops {label}."),
            format!("Your {}, router and {} line all stayed up.", if status.wireless || !status.monitoring { "Wi-Fi" } else { "connection" }, poss(&provider)),
        )
    };

    // ----- Signal path -----
    let live = &status.states;
    let lvl = |s: LayerState| match s {
        LayerState::Up => "ok",
        LayerState::Degraded => "warn",
        LayerState::Down => "bad",
        LayerState::Unknown => "unknown",
    };
    let ms = |l: &str| status.rtt.get(l).copied().flatten().map(|v| format!("{:.0} ms", v.max(1.0).round()));
    let wired = !status.wireless && status.monitoring;
    let since = label; // "today", "since 18:14", ...
    let fast = |l: &str| match ms(l) {
        Some(m) => format!(" Replies take {m} (thousandths of a second), which is normal."),
        None => String::new(),
    };
    // A short note under a node about what happened earlier, e.g. "1 drop since 18:14".
    let history = |n: usize, what: &str| -> Option<String> {
        (n > 0).then(|| format!("{} {since}", plural(n, what, &format!("{what}s"))))
    };

    // The circles and the line show what is happening RIGHT NOW. Earlier problems
    // are a small note under the circle, never a break in the line.
    let (wifi_detail, wifi_explain) = if live.wifi == LayerState::Down {
        ("Not connected".to_string(), "This computer has lost its connection to your router right now.".to_string())
    } else if wired {
        ("Plugged in".into(), "This computer is connected to your router with a cable, so Wi-Fi isn\u{2019}t involved.".into())
    } else if let Some(r) = status.rssi_dbm {
        let q = if r >= -60 { "Strong signal" } else if r >= -70 { "Good signal" } else if r >= -75 { "Fair signal" } else { "Weak signal" };
        (q.into(), format!("How well this computer hears your router over Wi-Fi. The signal is {} dBm: above \u{2212}60 is strong, below \u{2212}75 is weak and can cause drops.", verdict::minus(r)))
    } else {
        ("Connected".into(), "This computer is connected to your router over Wi-Fi.".into())
    };
    let wifi_note = history(wifi_drops.len(), "drop").or_else(|| history(wifi_weak.len(), "weak spell"));

    let (router_detail, router_explain) = if live.router == LayerState::Down {
        ("Not answering".to_string(), "Your router has stopped answering right now. The problem is inside your home, not with your provider.".to_string())
    } else if ms("router").is_some() {
        let earlier = if router_drops.is_empty() {
            format!(" It has answered every time {since}.")
        } else {
            format!(" It stopped answering {} {since}; when that happens the problem is inside your home, not with {provider}.", times(router_drops.len()))
        };
        ("Working".into(), format!("Culprit asks your router \u{201c}are you there?\u{201d} every {} seconds.{earlier}{}", settings.interval_secs, fast("router")))
    } else {
        ("Checking\u{2026}".into(), "Waiting for the first answer from your router.".into())
    };
    let router_note = history(router_drops.len(), "drop");

    let prov_down_now = live.provider == LayerState::Down
        || (live.internet == LayerState::Down && live.router != LayerState::Down && live.wifi != LayerState::Down);
    let (prov_detail, prov_explain) = if prov_down_now {
        ("Down right now".to_string(), format!("Your router is fine, but {} line isn\u{2019}t getting through. That\u{2019}s on {}\u{2019}s side.", poss(&provider), prov_cap))
    } else {
        let earlier = if prov_drops.is_empty() {
            format!(" No drops on {} side {since}.", poss(&provider))
        } else {
            format!(" It dropped {} {since} while your router was working, which points to a fault on {}\u{2019}s side.", times(prov_drops.len()), prov_cap)
        };
        if status.provider_hop.is_none() && status.monitoring {
            ("Working".into(), format!("{}\u{2019}s equipment doesn\u{2019}t answer checks directly, so Culprit judges it by whether the internet can be reached.{earlier}", prov_cap))
        } else if ms("provider").is_some() {
            ("Working".into(), format!("The first part of {} network, just past your router. Culprit checks it every {} seconds.{earlier}{}", poss(&provider), settings.interval_secs, fast("provider")))
        } else {
            ("Checking\u{2026}".into(), format!("Finding the first part of {} network.", poss(&provider)))
        }
    };
    let prov_note = history(prov_drops.len(), "drop");

    let (inet_detail, inet_explain) = match live.internet {
        LayerState::Down if !prov_down_now => ("Can\u{2019}t reach it".to_string(), "None of the big public servers Culprit checks are answering.".to_string()),
        LayerState::Down => ("Can\u{2019}t reach it".to_string(), format!("Nothing past {} line is reachable while it\u{2019}s down.", poss(&provider))),
        LayerState::Degraded => ("Slow".into(), format!("The internet is answering, but slowly.{}", ms("internet").map(|m| format!(" Replies take {m}.")).unwrap_or_default())),
        _ if ms("internet").is_some() => ("Working".into(), format!("Culprit checks three big public servers (Cloudflare, Google and Quad9). The internet only counts as down if all three stop answering.{}", fast("internet"))),
        _ => ("Checking\u{2026}".into(), "Waiting for the first answer from the internet.".into()),
    };
    let inet_note = history(dns_fails.len(), "lookup failure");

    let computer = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    let computer_detail = if computer.is_empty() { status.iface.clone() } else { title_case(&computer) };
    let link_name = if wired { "Cable" } else { "Wi-Fi" };
    let node = |name: String, detail: String, level: &str, explain: String, note: Option<String>| PathNode { name, detail, level: level.into(), explain, note };
    let path = vec![
        node("This computer".into(), computer_detail, "ok", "The computer Culprit is running on. Every check starts here.".into(), None),
        node(link_name.into(), wifi_detail, lvl(live.wifi), wifi_explain, wifi_note),
        node("Router".into(), router_detail, lvl(live.router), router_explain, router_note),
        node(prov_cap.clone(), prov_detail, if prov_down_now { "bad" } else if live.provider == LayerState::Unknown { "ok" } else { lvl(live.provider) }, prov_explain, prov_note),
        node("Internet".into(), inet_detail, lvl(live.internet), inet_explain, inet_note),
    ];

    // The line is broken only where the connection is broken right now.
    let mut breaks = vec![];
    let brk = |link: usize| PathBreak { link, caption: "Broken here now".into(), level: "bad".into() };
    if live.wifi == LayerState::Down {
        breaks.push(brk(0));
    } else if live.router == LayerState::Down {
        breaks.push(brk(1));
    } else if prov_down_now && live.provider == LayerState::Down {
        breaks.push(brk(2));
    } else if prov_down_now {
        breaks.push(brk(3));
    }

    // ----- Lanes -----
    let seg = |layer: Layer| -> Vec<Segment> {
        spans
            .iter()
            .filter(|s| s.layer == layer && s.state != LayerState::Up && s.state != LayerState::Unknown)
            .map(|s| Segment { start: s.start.max(from), end: s.end.min(to), level: lvl(s.state).into() })
            .chain(
                // Include what is happening right now.
                std::iter::once(()).filter(|_| status.monitoring && matches!(live.get(layer), LayerState::Down | LayerState::Degraded)).map(|_| Segment {
                    start: status.open_event.as_ref().map(|o| o.start).unwrap_or(status.ts - 5000).max(from),
                    end: to,
                    level: lvl(live.get(layer)).into(),
                }),
            )
            .collect()
    };
    let lane_summary = |drops: &[&Event], weak: &[&Event], noun_weak: &str| -> String {
        let mut parts = vec![];
        if !drops.is_empty() {
            parts.push(format!("{}, {}", plural(drops.len(), "drop", "drops"), fmt_duration_short(total(drops))));
        }
        if !weak.is_empty() {
            parts.push(plural(weak.len(), noun_weak, &format!("{noun_weak}s")).replace("spells", "spells"));
        }
        if parts.is_empty() { "no problems".into() } else { parts.join(", ") }
    };
    let router_slow: Vec<&Event> = events.iter().filter(|e| e.blame == Blame::Slow(Layer::Router)).collect();
    let prov_only: Vec<&Event> = events.iter().filter(|e| e.blame == Blame::Provider).collect();
    let prov_slow: Vec<&Event> = events.iter().filter(|e| e.blame == Blame::Slow(Layer::Provider)).collect();
    let upstream: Vec<&Event> = events.iter().filter(|e| e.blame == Blame::Upstream).collect();
    let inet_slow: Vec<&Event> = events.iter().filter(|e| e.blame == Blame::Slow(Layer::Internet)).collect();
    let inet_summary = if !upstream.is_empty() {
        lane_summary(&upstream, &inet_slow, "slow spell")
    } else if !prov_only.is_empty() {
        format!("follows {prov_cap}")
    } else if !inet_slow.is_empty() {
        plural(inet_slow.len(), "slow spell", "slow spells")
    } else if !dns_fails.is_empty() {
        plural(dns_fails.len(), "DNS failure", "DNS failures")
    } else {
        "no problems".into()
    };
    let lanes = vec![
        Lane { key: "wifi".into(), label: if status.wireless || !status.monitoring { "Wi-Fi".into() } else { "Cable".into() }, summary: lane_summary(&wifi_drops, &wifi_weak, "weak spell"), segments: seg(Layer::Wifi) },
        Lane { key: "router".into(), label: "Router".into(), summary: lane_summary(&router_drops, &router_slow, "slow spell"), segments: seg(Layer::Router) },
        Lane { key: "provider".into(), label: prov_cap.clone(), summary: lane_summary(&prov_only, &prov_slow, "slow spell"), segments: seg(Layer::Provider) },
        Lane { key: "internet".into(), label: "Internet".into(), summary: inet_summary, segments: seg(Layer::Internet) },
    ];

    // ----- Usage -----
    let bucket_ms = ((to - from) / 96).max(60_000) / 60_000 * 60_000;
    let ub = store.usage(from, to, bucket_ms).unwrap_or_default();
    let buckets = ub
        .iter()
        .map(|b| {
            let secs = bucket_ms as f64 / 1000.0;
            (b.ts, b.rx_bytes as f64 * 8.0 / secs / 1e6, b.tx_bytes as f64 * 8.0 / secs / 1e6)
        })
        .collect();
    let self_bytes = store.self_bytes(from, to);
    let today0 = Local::now().date_naive().and_hms_opt(0, 0, 0).and_then(|d| Local.from_local_datetime(&d).earliest()).map(|d| d.timestamp_millis()).unwrap_or(now - 86_400_000);
    let self_today = store.self_bytes(today0, now + 60_000);
    let usage_caption = format!(
        "Everything this computer downloaded and uploaded, in Mbps. Culprit\u{2019}s own checks used {} today.",
        fmt_bytes(self_today)
    );

    // ----- Speed -----
    let history = store.speed_tests(now - 30 * 86_400_000, now + 1, profile).unwrap_or_default();
    let tests = history.iter().skip(history.len().saturating_sub(12)).cloned().collect::<Vec<_>>();
    let g = settings.guaranteed_mbps;
    let below = if g > 0.0 { tests.iter().filter(|t| t.down_mbps < g).count() } else { 0 };
    let speed_caption = if tests.is_empty() {
        match status.next_speed_test {
            Some(t) if t < i64::MAX => format!("No speed tests yet. The first one runs at {}.", hhmm(t)),
            _ => "No speed tests yet.".into(),
        }
    } else if g <= 0.0 {
        "Add your minimum guaranteed speed in Settings to compare against it.".into()
    } else {
        let promised = format!("{prov_cap} promised at least {} Mbps.", g.round() as i64);
        let n = tests.len();
        match (n, below) {
            (1, 0) => format!("{promised} The only test so far came in above it."),
            (1, _) => format!("{promised} The only test so far came in under it."),
            (_, 0) => format!("{promised} All of the last {} came in above it.", number_word(n)),
            (_, k) => format!("{promised} {} of the last {} came in under it.", capitalise(&number_word(k)), number_word(n)),
        }
    };
    let median_down = verdict::median(tests.iter().map(|t| t.down_mbps));

    Overview {
        from,
        to,
        range_label: label.into(),
        provider: prov_cap,
        headline,
        support,
        path,
        breaks,
        lanes,
        gaps,
        events: event_rows(&events, &provider, now),
        usage: Usage { bucket_ms, buckets, self_bytes, self_today, caption: usage_caption },
        speed: SpeedSummary { guaranteed: g, tests, below, caption: speed_caption, median_down, history },
        has_data,
        watching_since: first_sample,
    }
}

pub fn fmt_bytes(b: i64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} bytes")
    }
}

fn fmt_duration_short(ms: i64) -> String {
    let m = (ms as f64 / 60_000.0).round() as i64;
    if ms < 60_000 {
        fmt_duration(ms)
    } else if m < 60 {
        format!("{m} min")
    } else {
        fmt_duration(ms)
    }
}

fn number_word(n: usize) -> String {
    const W: [&str; 13] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    W.get(n).map(|s| s.to_string()).unwrap_or_else(|| n.to_string())
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn title_case(s: &str) -> String {
    if s.chars().any(|c| c.is_lowercase()) {
        s.into()
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------------------
// Complaint-pack summary
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct PackSummary {
    pub from: Ts,
    pub to: Ts,
    pub provider_drops: usize,
    pub provider_downtime_ms: i64,
    pub longest: Option<EventRow>,
    pub evening_drops: usize,
    pub night_drops: usize,
    pub day_drops: usize,
    pub tests: Vec<SpeedTest>,
    pub tests_below: usize,
    pub provider_events: Vec<EventRow>,
    pub other_events: usize,
    pub not_monitoring_ms: i64,
}

pub fn pack_summary(store: &Store, settings: &Settings, profile: i64, from: Ts, to: Ts) -> PackSummary {
    let provider = settings.provider();
    let events = store.events(from, to, profile).unwrap_or_default();
    let rows = event_rows(&events, &provider, to);
    let prov: Vec<EventRow> = rows.iter().filter(|r| r.provider && r.outage).cloned().collect();
    let tests = store.speed_tests(from, to, profile).unwrap_or_default();
    let g = settings.guaranteed_mbps;
    let hour = |ts: Ts| Local.timestamp_millis_opt(ts).single().map(|d| chrono::Timelike::hour(&d)).unwrap_or(12);
    let not_monitoring_ms = store.gaps(from, to).unwrap_or_default().iter().map(|g| g.end.min(to) - g.start.max(from)).sum();
    PackSummary {
        from,
        to,
        provider_drops: prov.len(),
        provider_downtime_ms: prov.iter().map(|r| r.duration_ms).sum(),
        longest: prov.iter().max_by_key(|r| r.duration_ms).cloned(),
        evening_drops: prov.iter().filter(|r| (18..24).contains(&hour(r.start))).count(),
        night_drops: prov.iter().filter(|r| (0..7).contains(&hour(r.start))).count(),
        day_drops: prov.iter().filter(|r| (7..18).contains(&hour(r.start))).count(),
        tests_below: if g > 0.0 { tests.iter().filter(|t| t.down_mbps < g).count() } else { 0 },
        tests,
        other_events: rows.len() - prov.len(),
        provider_events: prov,
        not_monitoring_ms,
    }
}
