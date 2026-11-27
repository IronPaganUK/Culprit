//! Headless monitor (milestone M1): runs the layered checks and prints events.
//!
//!   culprit-cli [--db PATH]            monitor and print status changes + events
//!   culprit-cli export --days 14 DIR   write a complaint pack
//!   culprit-cli demo DIR               write a complaint pack from demo data

use std::path::PathBuf;

use culprit_core::{export, monitor, report, types::now_ms, Store};

fn default_db() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("uk.ironpagan.culprit").join("culprit.db")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut db = default_db();
    if let Some(i) = args.iter().position(|a| a == "--db") {
        db = PathBuf::from(&args[i + 1]);
    }
    match args.first().map(|s| s.as_str()) {
        Some("export") => {
            let days: i64 = args.iter().position(|a| a == "--days").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(14);
            let dir = PathBuf::from(args.last().unwrap());
            let store = Store::open(&db).expect("open db");
            let now = now_ms();
            let s = store.settings();
            let files = export::export_pack(&store, &s, store.home_profile_id(), now - days * 86_400_000, now, &dir).expect("export");
            for f in files {
                println!("wrote {}", f.display());
            }
        }
        Some("demo") => {
            let dir = PathBuf::from(args.get(1).cloned().unwrap_or_else(|| ".".into()));
            let store = Store::open_in_memory().unwrap();
            let now = now_ms();
            culprit_core::demo::seed(&store, now);
            let s = store.settings();
            let st = culprit_core::demo::status(&store, now);
            let ov = report::build(&store, &s, &st, now - 86_400_000, now);
            println!("{}\n{}", ov.headline, ov.support);
            if args.iter().any(|a| a == "--json") {
                println!("{}", serde_json::to_string_pretty(&ov).unwrap());
            }
            for f in export::export_pack(&store, &s, store.home_profile_id(), now - 14 * 86_400_000, now, &dir).expect("export") {
                println!("wrote {}", f.display());
            }
        }
        _ => {
            let store = Store::open(&db).expect("open db");
            println!("Culprit headless monitor. Database: {}", db.display());
            let h = monitor::start(store);
            let mut st = h.status.clone();
            let mut notices = h.notices.subscribe();
            let mut last = String::new();
            loop {
                tokio::select! {
                    r = st.changed() => {
                        if r.is_err() { break; }
                        let s = st.borrow().clone();
                        let line = format!(
                            "wifi={:?} router={:?} provider={:?} internet={:?} dns={:?} | {}",
                            s.states.wifi, s.states.router, s.states.provider, s.states.internet, s.states.dns, s.sentence
                        );
                        if line != last {
                            println!("{} {line}", report::hhmm(s.ts));
                            println!("      gateway={:?} hop={:?} ({:?}) rssi={:?} rtt={:?}", s.gateway, s.provider_hop, s.provider_method, s.rssi_dbm, s.rtt);
                            last = line;
                        }
                    }
                    Ok(n) = notices.recv() => println!("** {}: {}", n.title, n.body),
                }
            }
        }
    }
}
