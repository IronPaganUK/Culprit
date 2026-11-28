//! SQLite storage in the OS app-data directory.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};

use crate::settings::Settings;
use crate::types::*;

pub type Result<T> = std::result::Result<T, rusqlite::Error>;

/// Raw samples are kept this long, then folded into 1-minute aggregates.
pub const RAW_RETENTION_MS: i64 = 7 * 86_400_000;
/// 1-minute aggregates are kept this long.
pub const AGG_RETENTION_MS: i64 = 90 * 86_400_000;

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS samples (
  ts INTEGER NOT NULL, layer TEXT NOT NULL, rtt_ms REAL, ok INTEGER NOT NULL, profile_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS samples_ts ON samples(ts);
CREATE TABLE IF NOT EXISTS samples_minute (
  minute INTEGER NOT NULL, layer TEXT NOT NULL, n INTEGER NOT NULL, ok_n INTEGER NOT NULL,
  rtt_avg REAL, rtt_max REAL, profile_id INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (minute, layer, profile_id)
);
CREATE TABLE IF NOT EXISTS spans (
  layer TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, state TEXT NOT NULL, profile_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS spans_end ON spans(end);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, start INTEGER NOT NULL, end INTEGER, blame TEXT NOT NULL,
  layer_states_json TEXT NOT NULL, notes TEXT, profile_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS events_start ON events(start);
CREATE TABLE IF NOT EXISTS gaps (
  start INTEGER NOT NULL, end INTEGER NOT NULL, kind TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS speed_tests (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, down_mbps REAL NOT NULL, up_mbps REAL NOT NULL,
  latency REAL NOT NULL, bytes_used INTEGER NOT NULL, capped INTEGER NOT NULL, backend TEXT NOT NULL,
  trigger TEXT NOT NULL DEFAULT 'scheduled', profile_id INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS usage (
  minute INTEGER PRIMARY KEY, rx_bytes INTEGER NOT NULL, tx_bytes INTEGER NOT NULL, self_bytes INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS network_profiles (
  id INTEGER PRIMARY KEY AUTOINCREMENT, fingerprint TEXT NOT NULL UNIQUE, label TEXT NOT NULL,
  ssid TEXT, gateway TEXT, created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);
"#;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Profile {
    pub id: i64,
    pub label: String,
    pub ssid: Option<String>,
    pub gateway: Option<String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        Ok(Store { conn: Arc::new(Mutex::new(conn)) })
    }

    pub fn open_in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Ok(Store { conn: Arc::new(Mutex::new(conn)) })
    }

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ----- key/value ---------------------------------------------------------

    pub fn get_kv(&self, k: &str) -> Option<String> {
        self.c().query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set_kv(&self, k: &str, v: &str) -> Result<()> {
        self.c().execute("INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v", params![k, v])?;
        Ok(())
    }

    pub fn settings(&self) -> Settings {
        self.get_kv("settings").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.set_kv("settings", &serde_json::to_string(s).unwrap())
    }

    // ----- samples -----------------------------------------------------------

    pub fn insert_samples(&self, ts: Ts, rows: &[(Layer, Option<f64>)], profile_id: i64) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        {
            let mut st = tx.prepare_cached("INSERT INTO samples(ts,layer,rtt_ms,ok,profile_id) VALUES(?1,?2,?3,?4,?5)")?;
            for (layer, rtt) in rows {
                st.execute(params![ts, layer.as_str(), rtt, rtt.is_some() as i32, profile_id])?;
            }
        }
        tx.commit()
    }

    /// Fold raw samples older than 7 days into 1-minute aggregates, drop old data.
    pub fn compact(&self, now: Ts) -> Result<()> {
        let cutoff = now - RAW_RETENTION_MS;
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO samples_minute(minute,layer,n,ok_n,rtt_avg,rtt_max,profile_id)
             SELECT (ts/60000)*60000, layer, COUNT(*), SUM(ok), AVG(rtt_ms), MAX(rtt_ms), profile_id
             FROM samples WHERE ts < ?1 GROUP BY (ts/60000), layer, profile_id",
            [cutoff],
        )?;
        tx.execute("DELETE FROM samples WHERE ts < ?1", [cutoff])?;
        tx.execute("DELETE FROM samples_minute WHERE minute < ?1", [now - AGG_RETENTION_MS])?;
        tx.execute("DELETE FROM spans WHERE end < ?1", [now - AGG_RETENTION_MS])?;
        tx.execute("DELETE FROM usage WHERE minute < ?1", [now - AGG_RETENTION_MS])?;
        tx.execute("DELETE FROM gaps WHERE end < ?1", [now - AGG_RETENTION_MS])?;
        tx.commit()
    }

    /// When monitoring first started (raw samples or their 1-minute aggregates).
    pub fn first_sample_ts(&self) -> Option<Ts> {
        self.c()
            .query_row("SELECT MIN(t) FROM (SELECT MIN(ts) t FROM samples UNION ALL SELECT MIN(minute) FROM samples_minute)", [], |r| r.get::<_, Option<Ts>>(0))
            .ok()
            .flatten()
    }

    pub fn last_sample_ts(&self) -> Option<Ts> {
        self.c().query_row("SELECT MAX(ts) FROM samples", [], |r| r.get::<_, Option<Ts>>(0)).ok().flatten()
    }

    /// Latency series for a layer, bucketed (avg rtt per bucket).
    pub fn latency_series(&self, layer: Layer, from: Ts, to: Ts, bucket_ms: i64) -> Result<Vec<(Ts, f64)>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT (ts/?4)*?4 b, AVG(rtt_ms) FROM samples WHERE layer=?1 AND ts>=?2 AND ts<?3 AND ok=1 GROUP BY b ORDER BY b",
        )?;
        let rows = st.query_map(params![layer.as_str(), from, to, bucket_ms], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    pub fn median_rtt(&self, layer: Layer, from: Ts, to: Ts) -> Option<f64> {
        let c = self.c();
        let mut st = c.prepare("SELECT rtt_ms FROM samples WHERE layer=?1 AND ts>=?2 AND ts<?3 AND ok=1").ok()?;
        let v: Vec<f64> = st.query_map(params![layer.as_str(), from, to], |r| r.get(0)).ok()?.filter_map(|x| x.ok()).collect();
        crate::verdict::median(v.into_iter())
    }

    // ----- spans (lanes) ----------------------------------------------------

    pub fn insert_span(&self, s: &Span, profile_id: i64) -> Result<()> {
        if s.end <= s.start {
            return Ok(());
        }
        self.c().execute(
            "INSERT INTO spans(layer,start,end,state,profile_id) VALUES(?1,?2,?3,?4,?5)",
            params![s.layer.as_str(), s.start, s.end, s.state.as_str(), profile_id],
        )?;
        Ok(())
    }

    pub fn spans(&self, from: Ts, to: Ts, profile_id: i64) -> Result<Vec<Span>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT layer,start,end,state FROM spans WHERE end>?1 AND start<?2 AND profile_id=?3 AND state!='up' ORDER BY start",
        )?;
        let rows = st.query_map(params![from, to, profile_id], |r| {
            let l: String = r.get(0)?;
            let s: String = r.get(3)?;
            Ok(Span { layer: Layer::parse(&l).unwrap_or(Layer::Internet), start: r.get(1)?, end: r.get(2)?, state: LayerState::parse(&s) })
        })?;
        rows.collect()
    }

    // ----- events -----------------------------------------------------------

    pub fn open_event(&self, start: Ts, blame: Blame, states: &LayerStates, profile_id: i64) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO events(start,end,blame,layer_states_json,profile_id) VALUES(?1,NULL,?2,?3,?4)",
            params![start, blame.key(), serde_json::to_string(states).unwrap(), profile_id],
        )?;
        Ok(c.last_insert_rowid())
    }

    /// Remove an event that turned out not to be real (e.g. the adapter switching off for sleep).
    pub fn discard_event(&self, id: i64) -> Result<()> {
        self.c().execute("DELETE FROM events WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn close_event(&self, id: i64, end: Ts, states: &LayerStates) -> Result<()> {
        self.c().execute(
            "UPDATE events SET end=?2, layer_states_json=?3 WHERE id=?1",
            params![id, end, serde_json::to_string(states).unwrap()],
        )?;
        Ok(())
    }

    pub fn insert_event(&self, e: &Event) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO events(start,end,blame,layer_states_json,notes,profile_id) VALUES(?1,?2,?3,?4,?5,?6)",
            params![e.start, e.end, e.blame.key(), serde_json::to_string(&e.states).unwrap(), e.notes, e.profile_id],
        )?;
        Ok(c.last_insert_rowid())
    }

    /// Close any events left open by a crash or power cut.
    pub fn close_dangling_events(&self) -> Result<()> {
        self.c().execute(
            "UPDATE events SET end = (SELECT MAX(ts) FROM samples WHERE samples.ts >= events.start) WHERE end IS NULL",
            [],
        )?;
        self.c().execute("UPDATE events SET end = start WHERE end IS NULL", [])?;
        Ok(())
    }

    pub fn events(&self, from: Ts, to: Ts, profile_id: i64) -> Result<Vec<Event>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,start,end,blame,layer_states_json,notes,profile_id FROM events
             WHERE (end IS NULL OR end>?1) AND start<?2 AND profile_id=?3 ORDER BY start",
        )?;
        let rows = st.query_map(params![from, to, profile_id], |r| {
            let b: String = r.get(3)?;
            let js: String = r.get(4)?;
            Ok(Event {
                id: r.get(0)?,
                start: r.get(1)?,
                end: r.get(2)?,
                blame: Blame::parse(&b).unwrap_or(Blame::Upstream),
                states: serde_json::from_str(&js).unwrap_or_default(),
                notes: r.get(5)?,
                profile_id: r.get(6)?,
            })
        })?;
        rows.collect()
    }

    // ----- gaps -------------------------------------------------------------

    pub fn insert_gap(&self, g: &Gap) -> Result<()> {
        if g.end <= g.start {
            return Ok(());
        }
        self.c().execute("INSERT INTO gaps(start,end,kind) VALUES(?1,?2,?3)", params![g.start, g.end, g.kind])?;
        Ok(())
    }

    pub fn gaps(&self, from: Ts, to: Ts) -> Result<Vec<Gap>> {
        let c = self.c();
        let mut st = c.prepare("SELECT start,end,kind FROM gaps WHERE end>?1 AND start<?2 ORDER BY start")?;
        let rows = st.query_map(params![from, to], |r| Ok(Gap { start: r.get(0)?, end: r.get(1)?, kind: r.get(2)? }))?;
        rows.collect()
    }

    // ----- speed tests ------------------------------------------------------

    pub fn insert_speed_test(&self, t: &SpeedTest) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO speed_tests(ts,down_mbps,up_mbps,latency,bytes_used,capped,backend,trigger,profile_id)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![t.ts, t.down_mbps, t.up_mbps, t.latency_ms, t.bytes_used, t.capped as i32, t.backend, t.trigger, t.profile_id],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn speed_tests(&self, from: Ts, to: Ts, profile_id: i64) -> Result<Vec<SpeedTest>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,ts,down_mbps,up_mbps,latency,bytes_used,capped,backend,trigger,profile_id FROM speed_tests
             WHERE ts>=?1 AND ts<?2 AND profile_id=?3 ORDER BY ts",
        )?;
        let rows = st.query_map(params![from, to, profile_id], |r| {
            Ok(SpeedTest {
                id: r.get(0)?,
                ts: r.get(1)?,
                down_mbps: r.get(2)?,
                up_mbps: r.get(3)?,
                latency_ms: r.get(4)?,
                bytes_used: r.get(5)?,
                capped: r.get::<_, i32>(6)? != 0,
                backend: r.get(7)?,
                trigger: r.get(8)?,
                profile_id: r.get(9)?,
            })
        })?;
        rows.collect()
    }

    pub fn last_speed_test(&self, profile_id: i64) -> Option<SpeedTest> {
        self.speed_tests(0, i64::MAX, profile_id).ok()?.pop()
    }

    // ----- usage ------------------------------------------------------------

    pub fn add_usage(&self, minute: Ts, rx: i64, tx: i64, self_bytes: i64) -> Result<()> {
        self.c().execute(
            "INSERT INTO usage(minute,rx_bytes,tx_bytes,self_bytes) VALUES(?1,?2,?3,?4)
             ON CONFLICT(minute) DO UPDATE SET rx_bytes=rx_bytes+excluded.rx_bytes,
               tx_bytes=tx_bytes+excluded.tx_bytes, self_bytes=self_bytes+excluded.self_bytes",
            params![minute, rx, tx, self_bytes],
        )?;
        Ok(())
    }

    pub fn usage(&self, from: Ts, to: Ts, bucket_ms: i64) -> Result<Vec<UsageBucket>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT (minute/?3)*?3 b, SUM(rx_bytes), SUM(tx_bytes), SUM(self_bytes) FROM usage
             WHERE minute>=?1 AND minute<?2 GROUP BY b ORDER BY b",
        )?;
        let rows = st.query_map(params![from, to, bucket_ms], |r| {
            Ok(UsageBucket { ts: r.get(0)?, rx_bytes: r.get(1)?, tx_bytes: r.get(2)?, self_bytes: r.get(3)? })
        })?;
        rows.collect()
    }

    pub fn self_bytes(&self, from: Ts, to: Ts) -> i64 {
        self.c()
            .query_row("SELECT COALESCE(SUM(self_bytes),0) FROM usage WHERE minute>=?1 AND minute<?2", params![from, to], |r| r.get(0))
            .unwrap_or(0)
    }

    // ----- network profiles -------------------------------------------------

    /// Find or create the profile for a network fingerprint.
    /// The first network ever seen is labelled "Home".
    pub fn profile_for(&self, fingerprint: &str, ssid: Option<&str>, gateway: Option<&str>, now: Ts) -> Result<Profile> {
        let c = self.c();
        if let Some(p) = c
            .query_row("SELECT id,label,ssid,gateway FROM network_profiles WHERE fingerprint=?1", [fingerprint], |r| {
                Ok(Profile { id: r.get(0)?, label: r.get(1)?, ssid: r.get(2)?, gateway: r.get(3)? })
            })
            .optional()?
        {
            return Ok(p);
        }
        let count: i64 = c.query_row("SELECT COUNT(*) FROM network_profiles", [], |r| r.get(0))?;
        let label = if count == 0 {
            "Home".to_string()
        } else {
            ssid.map(|s| s.to_string()).unwrap_or_else(|| format!("Network {}", count + 1))
        };
        c.execute(
            "INSERT INTO network_profiles(fingerprint,label,ssid,gateway,created) VALUES(?1,?2,?3,?4,?5)",
            params![fingerprint, label, ssid, gateway, now],
        )?;
        Ok(Profile { id: c.last_insert_rowid(), label, ssid: ssid.map(Into::into), gateway: gateway.map(Into::into) })
    }

    pub fn profiles(&self) -> Result<Vec<Profile>> {
        let c = self.c();
        let mut st = c.prepare("SELECT id,label,ssid,gateway FROM network_profiles ORDER BY id")?;
        let rows = st.query_map([], |r| Ok(Profile { id: r.get(0)?, label: r.get(1)?, ssid: r.get(2)?, gateway: r.get(3)? }))?;
        rows.collect()
    }

    pub fn home_profile_id(&self) -> i64 {
        self.c().query_row("SELECT MIN(id) FROM network_profiles", [], |r| r.get::<_, Option<i64>>(0)).ok().flatten().unwrap_or(1)
    }
}
