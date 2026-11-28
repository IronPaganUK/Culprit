use super::*;
use crate::types::LayerState::{self, *};

fn st(wifi: LayerState, router: LayerState, provider: LayerState, internet: LayerState, dns: LayerState) -> LayerStates {
    LayerStates { wifi, router, provider, internet, dns, ..Default::default() }
}

const ALL_STATES: [LayerState; 4] = [Up, Degraded, Down, Unknown];

// ----- classify: every row of the blame table -------------------------------------

#[test]
fn row1_wifi_down_always_wins() {
    for r in ALL_STATES {
        for p in ALL_STATES {
            for i in ALL_STATES {
                for d in ALL_STATES {
                    assert_eq!(classify(&st(Down, r, p, i, d)), Some(Blame::Wifi), "{r:?} {p:?} {i:?} {d:?}");
                }
            }
        }
    }
}

#[test]
fn row2_weak_signal_with_loss() {
    let mut s = st(Up, Degraded, Up, Up, Up);
    s.rssi_dbm = Some(-81);
    s.router_loss = true;
    assert_eq!(classify(&s), Some(Blame::WifiWeak));
    // Weak signal but no loss: nothing to report.
    s.router_loss = false;
    s.router = Up;
    assert_eq!(classify(&s), None);
    // Loss but strong signal: not a Wi-Fi verdict.
    s.rssi_dbm = Some(-52);
    s.router_loss = true;
    assert_eq!(classify(&s), None);
    // Exactly at the threshold is not weak.
    s.rssi_dbm = Some(WEAK_RSSI_DBM);
    assert_eq!(classify(&s), None);
}

#[test]
fn row3_router_down() {
    for w in [Up, Degraded, Unknown] {
        for p in ALL_STATES {
            for i in ALL_STATES {
                for d in ALL_STATES {
                    assert_eq!(classify(&st(w, Down, p, i, d)), Some(Blame::Router), "{w:?} {p:?} {i:?} {d:?}");
                }
            }
        }
    }
}

#[test]
fn row4_provider_down() {
    for d in ALL_STATES {
        assert_eq!(classify(&st(Up, Up, Down, Down, d)), Some(Blame::Provider));
        assert_eq!(classify(&st(Up, Degraded, Down, Down, d)), Some(Blame::Provider));
    }
}

#[test]
fn row5_upstream() {
    for p in [Up, Degraded, Unknown] {
        for d in ALL_STATES {
            assert_eq!(classify(&st(Up, Up, p, Down, d)), Some(Blame::Upstream), "{p:?} {d:?}");
        }
    }
}

#[test]
fn row6_dns() {
    assert_eq!(classify(&st(Up, Up, Up, Up, Down)), Some(Blame::Dns));
    assert_eq!(classify(&st(Up, Up, Unknown, Up, Down)), Some(Blame::Dns));
    // Slow internet plus DNS failure: DNS is the more useful verdict.
    assert_eq!(classify(&st(Up, Up, Up, Degraded, Down)), Some(Blame::Dns));
}

#[test]
fn row7_slow_blames_first_degraded_layer() {
    assert_eq!(classify(&st(Up, Up, Up, Degraded, Up)), Some(Blame::Slow(Layer::Internet)));
    assert_eq!(classify(&st(Up, Up, Degraded, Degraded, Up)), Some(Blame::Slow(Layer::Provider)));
    assert_eq!(classify(&st(Up, Degraded, Degraded, Degraded, Up)), Some(Blame::Slow(Layer::Router)));
    assert_eq!(classify(&st(Degraded, Degraded, Up, Degraded, Up)), Some(Blame::Slow(Layer::Wifi)));
}

#[test]
fn healthy_is_none() {
    assert_eq!(classify(&st(Up, Up, Up, Up, Up)), None);
    assert_eq!(classify(&st(Up, Up, Unknown, Up, Unknown)), None);
    assert_eq!(classify(&st(Unknown, Unknown, Unknown, Unknown, Unknown)), None);
    // Provider hop stops answering ICMP but the internet is fine: hop is rate-limiting.
    assert_eq!(classify(&st(Up, Up, Down, Up, Up)), None);
    // Degraded router alone with healthy internet is not reported.
    assert_eq!(classify(&st(Up, Degraded, Up, Up, Up)), None);
}

#[test]
fn exhaustive_table_is_total_and_consistent() {
    // Every combination yields a verdict that respects the top-down rules.
    for w in ALL_STATES {
        for r in ALL_STATES {
            for p in ALL_STATES {
                for i in ALL_STATES {
                    for d in ALL_STATES {
                        let v = classify(&st(w, r, p, i, d));
                        match v {
                            Some(Blame::Wifi) => assert_eq!(w, Down),
                            Some(Blame::Router) => assert!(w != Down && r == Down),
                            Some(Blame::Provider) => assert!(r != Down && p == Down && i == Down),
                            Some(Blame::Upstream) => assert!(p != Down && i == Down),
                            Some(Blame::Dns) => assert!(i != Down && d == Down),
                            Some(Blame::Slow(_)) => assert_eq!(i, Degraded),
                            Some(Blame::WifiWeak) => unreachable!("no rssi set"),
                            None => assert!(w != Down && r != Down && i != Down && i != Degraded),
                        }
                        if w != Down && r != Down && r != Unknown && i == Down {
                            assert!(v.is_some_and(|b| b.is_provider()), "internet down behind a working router must blame provider");
                        }
                    }
                }
            }
        }
    }
}

// ----- LayerTracker -----------------------------------------------------------

#[test]
fn tracker_down_after_three_fails() {
    let mut t = LayerTracker::new();
    assert_eq!(t.state(), Unknown);
    for i in 0..20 {
        t.push(i * 5000, Some(10.0));
    }
    assert_eq!(t.state(), Up);
    t.push(100_000, None);
    assert_eq!(t.state(), Up, "one lost ping on its own is noise");
    t.push(105_000, None);
    assert_eq!(t.state(), Degraded, "two lost in a minute is real loss");
    t.push(110_000, None);
    assert_eq!(t.state(), Down);
    assert_eq!(t.first_fail_ts(), Some(100_000));
    t.push(115_000, Some(10.0));
    assert_eq!(t.state(), Degraded, "recent loss still in the window");
    for i in 0..13 {
        t.push(120_000 + i * 5000, Some(10.0));
    }
    assert_eq!(t.state(), Up);
}

#[test]
fn tracker_latency_degraded() {
    let mut t = LayerTracker::new();
    for i in 0..30 {
        t.push(i * 5000, Some(14.0));
    }
    for i in 30..33 {
        t.push(i * 5000, Some(80.0));
    }
    assert_eq!(t.state(), Degraded);
}

#[test]
fn tracker_small_absolute_spike_is_not_slow() {
    let mut t = LayerTracker::new();
    for i in 0..30 {
        t.push(i * 5000, Some(2.0));
    }
    for i in 30..33 {
        t.push(i * 5000, Some(9.0));
    }
    assert_eq!(t.state(), Up);
}

// ----- EventTracker on synthetic timelines ------------------------------------

/// Run a timeline of (seconds, verdict) at 5 s cycles, return closed events (start s, end s, blame).
fn run(timeline: &[(i64, Option<Blame>)]) -> Vec<(i64, i64, Blame)> {
    let mut t = EventTracker::new();
    let mut out = vec![];
    let s = LayerStates::default();
    for (sec, v) in timeline {
        for c in t.update(sec * 1000, *v, &s, None) {
            if let EventChange::Closed { blame, start, end, .. } = c {
                out.push((start / 1000, end / 1000, blame));
            }
        }
    }
    if let Some(EventChange::Closed { blame, start, end, .. }) = t.flush(timeline.last().unwrap().0 * 1000) {
        out.push((start / 1000, end / 1000, blame));
    }
    out
}

fn timeline(segments: &[(i64, i64, Option<Blame>)]) -> Vec<(i64, Option<Blame>)> {
    let mut v = vec![];
    for (a, b, bl) in segments {
        let mut s = *a;
        while s < *b {
            v.push((s, *bl));
            s += 5;
        }
    }
    v
}

#[test]
fn single_outage_duration() {
    let tl = timeline(&[(0, 100, None), (100, 160, Some(Blame::Provider)), (160, 300, None)]);
    assert_eq!(run(&tl), vec![(100, 160, Blame::Provider)]);
}

#[test]
fn flaps_within_30s_merge() {
    let tl = timeline(&[
        (0, 50, None),
        (50, 70, Some(Blame::Provider)),
        (70, 90, None), // 20 s clear
        (90, 100, Some(Blame::Provider)),
        (100, 300, None),
    ]);
    assert_eq!(run(&tl), vec![(50, 100, Blame::Provider)]);
}

#[test]
fn gaps_over_30s_split() {
    let tl = timeline(&[
        (0, 50, None),
        (50, 70, Some(Blame::Provider)),
        (70, 120, None), // 50 s clear
        (120, 130, Some(Blame::Provider)),
        (130, 300, None),
    ]);
    assert_eq!(run(&tl), vec![(50, 70, Blame::Provider), (120, 130, Blame::Provider)]);
}

#[test]
fn different_blames_do_not_merge() {
    let tl = timeline(&[
        (0, 50, None),
        (50, 70, Some(Blame::Wifi)),
        (70, 80, None),
        (80, 100, Some(Blame::Provider)),
        (100, 300, None),
    ]);
    assert_eq!(run(&tl), vec![(50, 70, Blame::Wifi), (80, 100, Blame::Provider)]);
}

#[test]
fn direct_handover_between_blames() {
    let tl = timeline(&[(0, 50, None), (50, 70, Some(Blame::Router)), (70, 90, Some(Blame::Provider)), (90, 200, None)]);
    assert_eq!(run(&tl), vec![(50, 70, Blame::Router), (70, 90, Blame::Provider)]);
}

#[test]
fn still_open_at_end_is_flushed() {
    let tl = timeline(&[(0, 50, None), (50, 100, Some(Blame::Upstream))]);
    assert_eq!(run(&tl), vec![(50, 95, Blame::Upstream)]);
}

#[test]
fn start_hint_backdates() {
    let mut t = EventTracker::new();
    let s = LayerStates::default();
    let ch = t.update(20_000, Some(Blame::Provider), &s, Some(10_000));
    assert_eq!(ch, vec![EventChange::Opened { blame: Blame::Provider, start: 10_000, states: s }]);
}

// ----- Words ------------------------------------------------------------------

#[test]
fn durations_read_naturally() {
    assert_eq!(fmt_duration(48_000), "48 s");
    assert_eq!(fmt_duration(372_000), "6 min 12 s");
    assert_eq!(fmt_duration(245_000), "4 min 05 s");
    assert_eq!(fmt_duration(120_000), "2 min");
    assert_eq!(fmt_duration(3_900_000), "1 h 5 min");
}

#[test]
fn sentences() {
    let mut s = LayerStates::default();
    s.rssi_dbm = Some(-81);
    assert_eq!(short_description(Blame::WifiWeak, &s, "BT"), "Wi-Fi signal fell to \u{2212}81 dBm");
    assert_eq!(short_description(Blame::Provider, &s, "BT"), "Connection to BT lost, router still up");
    assert_eq!(describe(Blame::Router, 61_000, &s, "BT"), "Your router stopped responding for 1 min 01 s.");
    assert_eq!(possessive("Virgin Media"), "Virgin Media\u{2019}s");
    assert_eq!(possessive("Plusnet"), "Plusnet\u{2019}s");
}

#[test]
fn blame_keys_roundtrip() {
    for b in [
        Blame::Wifi,
        Blame::WifiWeak,
        Blame::Router,
        Blame::Provider,
        Blame::Upstream,
        Blame::Dns,
        Blame::Slow(Layer::Router),
        Blame::Slow(Layer::Internet),
    ] {
        assert_eq!(Blame::parse(&b.key()), Some(b));
    }
}
