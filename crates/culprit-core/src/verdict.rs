//! The verdict engine: per-layer health from raw samples, the blame table, and
//! turning a stream of verdicts into merged events.
//!
//! Everything here is pure (no I/O, time passed in) so it can be tested exhaustively.

use std::collections::VecDeque;

use crate::types::{Blame, Layer, LayerState, LayerStates, Ts};

/// RSSI below this counts as a weak signal.
pub const WEAK_RSSI_DBM: i32 = -75;
/// Events of the same blame closer than this are merged into one.
pub const MERGE_WINDOW_MS: i64 = 30_000;
/// Events shorter than this are logged but not notified.
pub const NOTIFY_MIN_MS: i64 = 10_000;
/// Consecutive failed cycles before a layer counts as down.
pub const DOWN_AFTER: usize = 3;

// ---------------------------------------------------------------------------
// The blame table. Evaluated top-down; the first match wins.
// ---------------------------------------------------------------------------

pub fn classify(s: &LayerStates) -> Option<Blame> {
    use LayerState::*;

    // 1. Wi-Fi / link down.
    if s.wifi == Down {
        return Some(Blame::Wifi);
    }
    // 2. Connected, weak signal, and loss.
    if s.wifi != Down && s.rssi_dbm.is_some_and(|r| r < WEAK_RSSI_DBM) && s.router_loss {
        return Some(Blame::WifiWeak);
    }
    let wifi_ok = matches!(s.wifi, Up | Degraded | Unknown);
    // 3. Router down.
    if wifi_ok && s.router == Down {
        return Some(Blame::Router);
    }
    // Unknown router (e.g. gateway ignores pings) does not stop us blaming further out.
    let router_ok = matches!(s.router, Up | Degraded | Unknown);
    // 4. Router fine, provider hop and internet down.
    if wifi_ok && router_ok && s.provider == Down && s.internet == Down {
        return Some(Blame::Provider);
    }
    // 5. Provider hop fine (or unknown), internet down.
    if wifi_ok && router_ok && matches!(s.provider, Up | Degraded | Unknown) && s.internet == Down {
        return Some(Blame::Upstream);
    }
    // 6. Everything answers, DNS failing.
    if wifi_ok && router_ok && matches!(s.internet, Up | Degraded) && s.dns == Down {
        return Some(Blame::Dns);
    }
    // 7. Internet slow: blame the first degraded layer.
    if s.internet == Degraded {
        let first = [Layer::Wifi, Layer::Router, Layer::Provider, Layer::Internet]
            .into_iter()
            .find(|l| s.get(*l) == Degraded)
            .unwrap_or(Layer::Internet);
        return Some(Blame::Slow(first));
    }
    None
}

// ---------------------------------------------------------------------------
// Per-layer health from raw samples.
// ---------------------------------------------------------------------------

/// Tracks recent samples for one pinged layer and derives Up / Degraded / Down.
///
/// * Down: no reply for `DOWN_AFTER` consecutive cycles.
/// * Degraded: > 2% loss over the last minute, or recent latency > 3x the rolling
///   median (and at least 15 ms above it, so a 2 ms router hitting 7 ms is not "slow").
#[derive(Debug, Clone)]
pub struct LayerTracker {
    /// (ts, rtt) where rtt None = lost.
    recent: VecDeque<(Ts, Option<f64>)>,
    /// Successful RTTs for the rolling median (last ~10 minutes).
    rtts: VecDeque<f64>,
    consecutive_fail: usize,
    /// When the current run of failures started (for backdating events).
    first_fail_ts: Option<Ts>,
    has_data: bool,
}

const WINDOW_MS: i64 = 60_000;
const MEDIAN_SAMPLES: usize = 120;
const MEDIAN_MIN_SAMPLES: usize = 10;

impl Default for LayerTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl LayerTracker {
    pub fn new() -> Self {
        LayerTracker {
            recent: VecDeque::new(),
            rtts: VecDeque::new(),
            consecutive_fail: 0,
            first_fail_ts: None,
            has_data: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn push(&mut self, ts: Ts, rtt: Option<f64>) {
        self.has_data = true;
        self.recent.push_back((ts, rtt));
        while self.recent.front().is_some_and(|(t, _)| ts - *t > WINDOW_MS) {
            self.recent.pop_front();
        }
        match rtt {
            Some(r) => {
                self.consecutive_fail = 0;
                self.first_fail_ts = None;
                self.rtts.push_back(r);
                if self.rtts.len() > MEDIAN_SAMPLES {
                    self.rtts.pop_front();
                }
            }
            None => {
                if self.consecutive_fail == 0 {
                    self.first_fail_ts = Some(ts);
                }
                self.consecutive_fail += 1;
            }
        }
    }

    pub fn loss_fraction(&self) -> f64 {
        if self.recent.is_empty() {
            return 0.0;
        }
        let lost = self.recent.iter().filter(|(_, r)| r.is_none()).count();
        lost as f64 / self.recent.len() as f64
    }

    pub fn any_loss(&self) -> bool {
        self.recent.iter().any(|(_, r)| r.is_none())
    }

    pub fn median(&self) -> Option<f64> {
        median(self.rtts.iter().copied())
    }

    /// Median of the last 3 replies: smooths single spikes.
    pub fn recent_rtt(&self) -> Option<f64> {
        let last: Vec<f64> = self.recent.iter().rev().filter_map(|(_, r)| *r).take(3).collect();
        median(last.into_iter())
    }

    pub fn last_rtt(&self) -> Option<f64> {
        self.recent.back().and_then(|(_, r)| *r)
    }

    pub fn first_fail_ts(&self) -> Option<Ts> {
        self.first_fail_ts
    }

    pub fn state(&self) -> LayerState {
        if !self.has_data {
            return LayerState::Unknown;
        }
        if self.consecutive_fail >= DOWN_AFTER {
            return LayerState::Down;
        }
        // Loss needs ~30 s of samples, or one lost ping at start-up reads as 50% loss.
        // A single lost ping is noise (busy routers skip the odd one), so it takes
        // at least two in the last minute to count as degraded.
        let lost = self.recent.iter().filter(|(_, r)| r.is_none()).count();
        if self.recent.len() >= 6 && lost >= 2 && self.loss_fraction() > 0.02 {
            return LayerState::Degraded;
        }
        if self.rtts.len() >= MEDIAN_MIN_SAMPLES {
            if let (Some(med), Some(cur)) = (self.median(), self.recent_rtt()) {
                if cur > med * 3.0 && cur > med + 15.0 {
                    return LayerState::Degraded;
                }
            }
        }
        LayerState::Up
    }
}

pub fn median(it: impl Iterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = it.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

// ---------------------------------------------------------------------------
// Verdicts over time -> merged events.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct OpenEvent {
    pub blame: Blame,
    pub start: Ts,
    /// Last cycle at which the blame was still active.
    pub last_seen: Ts,
    /// Set when the verdict cleared; the event closes at this time if the
    /// same blame does not return within the merge window.
    pub cleared_at: Option<Ts>,
    pub states: LayerStates,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventChange {
    Opened { blame: Blame, start: Ts, states: LayerStates },
    Closed { blame: Blame, start: Ts, end: Ts, states: LayerStates },
}

/// Turns per-cycle verdicts into events, merging flaps of the same blame within 30 s.
#[derive(Debug, Default, Clone)]
pub struct EventTracker {
    pub open: Option<OpenEvent>,
}

impl EventTracker {
    pub fn new() -> Self {
        Self { open: None }
    }

    /// Feed one cycle. `start_hint` backdates a new event to when the first
    /// failure was seen (a layer only counts as down after 3 cycles).
    pub fn update(&mut self, ts: Ts, verdict: Option<Blame>, states: &LayerStates, start_hint: Option<Ts>) -> Vec<EventChange> {
        let mut out = Vec::new();

        // Expire a cleared event that has stayed clear past the merge window.
        if let Some(open) = &self.open {
            if let Some(cleared) = open.cleared_at {
                let resumed_same = verdict == Some(open.blame);
                if ts - cleared >= MERGE_WINDOW_MS || (verdict.is_some() && !resumed_same) {
                    out.push(self.close_at(cleared));
                }
            }
        }

        match (verdict, self.open.as_mut()) {
            (Some(b), Some(open)) if open.blame == b => {
                open.last_seen = ts;
                open.cleared_at = None;
                // Keep the most severe snapshot as evidence (first one is fine for outages).
                if worse(states, &open.states) {
                    open.states = *states;
                }
            }
            (Some(b), Some(open)) => {
                // A different problem replaced the current one.
                let end = open.cleared_at.unwrap_or(ts);
                let _ = open;
                out.push(self.close_at(end));
                out.push(self.open_new(b, ts, states, start_hint));
            }
            (Some(b), None) => {
                out.push(self.open_new(b, ts, states, start_hint));
            }
            (None, Some(open)) => {
                if open.cleared_at.is_none() {
                    open.cleared_at = Some(ts);
                }
            }
            (None, None) => {}
        }
        out
    }

    /// Force-close (sleep, network change, shutdown).
    pub fn flush(&mut self, ts: Ts) -> Option<EventChange> {
        let end = self.open.as_ref()?.cleared_at.unwrap_or(ts);
        Some(self.close_at(end))
    }

    fn open_new(&mut self, blame: Blame, ts: Ts, states: &LayerStates, start_hint: Option<Ts>) -> EventChange {
        let start = start_hint.filter(|h| *h <= ts && ts - *h < 120_000).unwrap_or(ts);
        self.open = Some(OpenEvent { blame, start, last_seen: ts, cleared_at: None, states: *states });
        EventChange::Opened { blame, start, states: *states }
    }

    fn close_at(&mut self, end: Ts) -> EventChange {
        let o = self.open.take().expect("close without open event");
        EventChange::Closed { blame: o.blame, start: o.start, end: end.max(o.start), states: o.states }
    }
}

fn worse(a: &LayerStates, b: &LayerStates) -> bool {
    let score = |s: &LayerStates| {
        Layer::ALL
            .iter()
            .map(|l| match s.get(*l) {
                LayerState::Down => 2,
                LayerState::Degraded => 1,
                _ => 0,
            })
            .sum::<i32>()
    };
    score(a) > score(b)
}

// ---------------------------------------------------------------------------
// Plain English.
// ---------------------------------------------------------------------------

pub fn fmt_duration(ms: i64) -> String {
    let s = (ms.max(0) + 500) / 1000;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        let (m, r) = (s / 60, s % 60);
        if r == 0 {
            format!("{m} min")
        } else {
            format!("{m} min {r:02} s")
        }
    } else {
        let (h, m) = (s / 3600, (s % 3600) / 60);
        if m == 0 {
            format!("{h} h")
        } else {
            format!("{h} h {m} min")
        }
    }
}

/// The plain-English sentence for an event.
pub fn describe(blame: Blame, dur_ms: i64, states: &LayerStates, provider: &str) -> String {
    let dur = fmt_duration(dur_ms);
    match blame {
        Blame::Wifi => match states.rssi_dbm {
            Some(r) => format!("Your computer lost Wi-Fi for {dur}. Signal was {} dBm before it dropped.", minus(r)),
            None => format!("Your computer lost its connection to the router for {dur}."),
        },
        Blame::WifiWeak => format!("Weak Wi-Fi signal caused problems for {dur}."),
        Blame::Router => format!("Your router stopped responding for {dur}."),
        Blame::Provider => format!("Your router was fine, but the line beyond it went down for {dur}."),
        Blame::Upstream => format!("{} network couldn\u{2019}t reach the internet for {dur}.", possessive(provider)),
        Blame::Dns => format!("Websites failed to load because name lookups failed for {dur}. Switching DNS may help."),
        Blame::Slow(_) => match states.internet_rtt_ms {
            Some(ms) => format!("Your connection was slow (latency {} ms) for {dur}.", ms.round() as i64),
            None => format!("Your connection was slow for {dur}."),
        },
    }
}

/// Short description for the events table ("What happened").
pub fn short_description(blame: Blame, states: &LayerStates, provider: &str) -> String {
    match blame {
        Blame::Wifi if states.rssi_dbm.is_none() => "Connection to the router lost".into(),
        Blame::Wifi => "Wi-Fi connection lost".into(),
        Blame::WifiWeak => match states.rssi_dbm {
            Some(r) => format!("Wi-Fi signal fell to {} dBm", minus(r)),
            None => "Wi-Fi signal too weak".into(),
        },
        Blame::Router => "Router stopped responding".into(),
        Blame::Provider => format!("Connection to {provider} lost, router still up"),
        Blame::Upstream => format!("{provider} couldn\u{2019}t reach the internet, router still up"),
        Blame::Dns => "Name lookups (DNS) failing".into(),
        Blame::Slow(l) => {
            let where_ = match l {
                Layer::Wifi => "on Wi-Fi".to_string(),
                Layer::Router => "at the router".to_string(),
                Layer::Provider => format!("on {provider}\u{2019}s line"),
                _ => "to the internet".to_string(),
            };
            match states.internet_rtt_ms {
                Some(ms) => format!("Slow {where_}, {} ms latency", ms.round() as i64),
                None => format!("Slow {where_}"),
            }
        }
    }
}

/// Typographic minus for negative numbers.
pub fn minus(n: i32) -> String {
    if n < 0 {
        format!("\u{2212}{}", -n)
    } else {
        n.to_string()
    }
}

pub fn possessive(name: &str) -> String {
    if name.is_empty() || name.eq_ignore_ascii_case("your provider") {
        "Your provider\u{2019}s".into()
    } else if name.ends_with('s') {
        format!("{name}\u{2019}")
    } else {
        format!("{name}\u{2019}s")
    }
}

#[cfg(test)]
#[path = "verdict_tests.rs"]
mod tests;
