//! Synthetic history matching the art-direction mockup, for screenshots, UI work
//! and trying the complaint pack. Only used with `--demo` (a separate database).

use chrono::{Local, TimeZone, Timelike};
use rand::{Rng, SeedableRng};

use crate::settings::{DataMode, Settings};
use crate::store::Store;
use crate::types::*;

/// Most recent local time hh:mm strictly before `now`.
fn last_at(now: Ts, h: u32, m: u32) -> Ts {
    let d = Local.timestamp_millis_opt(now).unwrap();
    let mut t = d.date_naive().and_hms_opt(h, m, 0).unwrap();
    if Local.from_local_datetime(&t).earliest().unwrap().timestamp_millis() >= now {
        t -= chrono::Duration::days(1);
    }
    Local.from_local_datetime(&t).earliest().unwrap().timestamp_millis()
}

fn states(wifi: LayerState, router: LayerState, provider: LayerState, internet: LayerState, rssi: i32) -> LayerStates {
    LayerStates { wifi, router, provider, internet, dns: LayerState::Up, rssi_dbm: Some(rssi), router_loss: false, internet_rtt_ms: Some(14.0) }
}

pub fn seed(store: &Store, now: Ts) {
    use LayerState::*;
    if store.get_kv("demo_seeded").is_some() {
        return;
    }
    let mut rng = rand::rngs::StdRng::seed_from_u64(11);
    let fp = "demo:gateway|Home Wi-Fi";
    let profile = store.profile_for(fp, Some("Home Wi-Fi"), Some("192.168.1.254"), now - 31 * 86_400_000).unwrap().id;
    store
        .save_settings(&Settings {
            onboarded: true,
            provider_name: "BT".into(),
            plan_name: "BT Full Fibre 500".into(),
            guaranteed_mbps: 300.0,
            data_mode: DataMode::Standard,
            your_name: "Sam Example".into(),
            account_ref: "BT-0000000".into(),
            ..Settings::default()
        })
        .unwrap();

    let add = |start: Ts, dur_s: i64, blame: Blame, st: LayerStates| {
        let end = start + dur_s * 1000;
        store.insert_event(&Event { id: 0, start, end: Some(end), blame, states: st, notes: None, profile_id: profile }).unwrap();
        let span = |layer: Layer, state: LayerState| {
            store.insert_span(&Span { layer, start, end, state }, profile).unwrap();
        };
        match blame {
            Blame::Provider => {
                span(Layer::Provider, Down);
                span(Layer::Internet, Down);
            }
            Blame::WifiWeak => span(Layer::Wifi, Degraded),
            Blame::Wifi => {
                span(Layer::Wifi, Down);
                span(Layer::Router, Down);
                span(Layer::Internet, Down);
            }
            _ => {}
        }
    };

    // The last 24 hours, exactly as in the mockup.
    let pdown = states(Up, Up, Down, Down, -52);
    add(last_at(now, 21, 14), 372, Blame::Provider, pdown);
    add(last_at(now, 2, 47), 160, Blame::Provider, pdown);
    add(last_at(now, 13, 31), 48, Blame::Provider, pdown);
    let mut weak = states(Degraded, Degraded, Up, Up, -81);
    weak.router_loss = true;
    add(last_at(now, 11, 5), 245, Blame::WifiWeak, weak);
    let sleep_start = last_at(now, 4, 15);
    store.insert_gap(&Gap { start: sleep_start, end: sleep_start + 165 * 60_000, kind: "asleep".into() }).unwrap();

    // Earlier days: mostly evening drops, the odd Wi-Fi blip.
    for day in 1..30 {
        let base = now - day * 86_400_000;
        let n = rng.random_range(0..4);
        for _ in 0..n {
            let hour = if rng.random_bool(0.65) { rng.random_range(19..23) } else { rng.random_range(0..24) };
            let t = last_at(base, hour, rng.random_range(0..60));
            if t > now - 86_400_000 {
                continue;
            }
            add(t, rng.random_range(30..500), Blame::Provider, pdown);
        }
        if rng.random_bool(0.15) {
            let t = last_at(base, rng.random_range(8..20), rng.random_range(0..60));
            if t < now - 86_400_000 {
                add(t, rng.random_range(20..200), Blame::WifiWeak, weak);
            }
        }
        if rng.random_bool(0.3) {
            let t = last_at(base, 1, 0);
            if t < now - 86_400_000 {
                store.insert_gap(&Gap { start: t, end: t + rng.random_range(3..7) * 3_600_000, kind: "asleep".into() }).unwrap();
            }
        }
    }

    // Usage: one row per minute for 3 days, busy in the evening.
    for m in 0..(3 * 24 * 60) {
        let ts = (now - m * 60_000) / 60_000 * 60_000;
        let h = Local.timestamp_millis_opt(ts).unwrap().hour();
        let eve = (19..=23).contains(&h);
        let down_mbps = 25.0 + if eve { 150.0 } else { 0.0 } + rng.random::<f64>() * 55.0 + if m % 190 < 15 { 110.0 * rng.random::<f64>() } else { 0.0 };
        let up_mbps = 6.0 + rng.random::<f64>() * 9.0 + if eve { 10.0 } else { 0.0 };
        let rx = (down_mbps * 1e6 / 8.0 * 60.0) as i64;
        let tx = (up_mbps * 1e6 / 8.0 * 60.0) as i64;
        store.add_usage(ts, rx, tx, 6_700).unwrap();
    }

    // Speed tests: the mockup's twelve, over the last week.
    let v = [455.0, 448.0, 431.0, 276.0, 462.0, 410.0, 289.0, 447.0, 452.0, 438.0, 470.0, 412.0];
    for (i, d) in v.iter().enumerate() {
        let ts = now - (11 - i as i64) * 14 * 3_600_000 - 3_600_000;
        store
            .insert_speed_test(&SpeedTest {
                id: 0,
                ts,
                down_mbps: *d,
                up_mbps: 70.0 + rng.random::<f64>() * 20.0,
                latency_ms: 12.0 + rng.random::<f64>() * 6.0,
                bytes_used: 98_000_000,
                capped: false,
                backend: "cloudflare".into(),
                trigger: "scheduled".into(),
                profile_id: profile,
            })
            .unwrap();
    }
    store.set_kv("demo_seeded", "1").unwrap();
}

/// A live status to go with the demo history (no real probes run in demo mode).
pub fn status(store: &Store, now: Ts) -> crate::monitor::Status {
    let mut rtt = std::collections::HashMap::new();
    rtt.insert("router".to_string(), Some(2.0));
    rtt.insert("provider".to_string(), Some(9.0));
    rtt.insert("internet".to_string(), Some(14.0));
    rtt.insert("dns".to_string(), Some(18.0));
    let next = {
        let t = last_at(now, 19, 40);
        if t < now { t + 86_400_000 } else { t }
    };
    crate::monitor::Status {
        ts: now,
        monitoring: true,
        states: LayerStates {
            wifi: LayerState::Up,
            router: LayerState::Up,
            provider: LayerState::Up,
            internet: LayerState::Up,
            dns: LayerState::Up,
            rssi_dbm: Some(-52),
            router_loss: false,
            internet_rtt_ms: Some(14.0),
        },
        level: "ok".into(),
        sentence: "Your connection is working.".into(),
        open_event: None,
        profile_id: store.home_profile_id(),
        profile_label: "Home".into(),
        ssid: Some("Home Wi-Fi".into()),
        wireless: true,
        iface: "Wi-Fi".into(),
        gateway: Some("192.168.1.254".into()),
        provider_hop: Some("172.16.13.1".into()),
        provider_method: Some("ping".into()),
        rssi_dbm: Some(-52),
        rtt,
        metered: false,
        interval_secs: 5,
        next_speed_test: Some(next),
        speed_test_running: false,
        speed_test_note: None,
    }
}
