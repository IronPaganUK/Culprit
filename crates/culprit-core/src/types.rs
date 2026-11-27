//! Shared types: layers, layer states, blame labels and events.

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch. Everything in the store uses this.
pub type Ts = i64;

pub fn now_ms() -> Ts {
    chrono::Utc::now().timestamp_millis()
}

/// The five things Culprit checks, from nearest to furthest away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// Wi-Fi or wired local link on this computer.
    Wifi,
    /// The default gateway (home router).
    Router,
    /// The first public hop beyond the router.
    Provider,
    /// Public anchors such as 1.1.1.1.
    Internet,
    /// Name lookups.
    Dns,
}

impl Layer {
    pub const ALL: [Layer; 5] = [Layer::Wifi, Layer::Router, Layer::Provider, Layer::Internet, Layer::Dns];

    pub fn as_str(self) -> &'static str {
        match self {
            Layer::Wifi => "wifi",
            Layer::Router => "router",
            Layer::Provider => "provider",
            Layer::Internet => "internet",
            Layer::Dns => "dns",
        }
    }

    pub fn parse(s: &str) -> Option<Layer> {
        Layer::ALL.into_iter().find(|l| l.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerState {
    Up,
    Degraded,
    Down,
    Unknown,
}

impl LayerState {
    pub fn as_str(self) -> &'static str {
        match self {
            LayerState::Up => "up",
            LayerState::Degraded => "degraded",
            LayerState::Down => "down",
            LayerState::Unknown => "unknown",
        }
    }
    pub fn parse(s: &str) -> LayerState {
        match s {
            "up" => LayerState::Up,
            "degraded" => LayerState::Degraded,
            "down" => LayerState::Down,
            _ => LayerState::Unknown,
        }
    }
    pub fn is_up_or_unknown(self) -> bool {
        matches!(self, LayerState::Up | LayerState::Unknown)
    }
}

/// A snapshot of every layer at one check cycle, plus the context the verdict needs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayerStates {
    pub wifi: LayerState,
    pub router: LayerState,
    pub provider: LayerState,
    pub internet: LayerState,
    pub dns: LayerState,
    /// Latest Wi-Fi signal in dBm, if this is a wireless link and the OS told us.
    pub rssi_dbm: Option<i32>,
    /// True when the router saw any packet loss in the last minute.
    pub router_loss: bool,
    /// Latest internet latency, used in the "slow" sentence.
    pub internet_rtt_ms: Option<f64>,
}

impl Default for LayerStates {
    fn default() -> Self {
        LayerStates {
            wifi: LayerState::Unknown,
            router: LayerState::Unknown,
            provider: LayerState::Unknown,
            internet: LayerState::Unknown,
            dns: LayerState::Unknown,
            rssi_dbm: None,
            router_loss: false,
            internet_rtt_ms: None,
        }
    }
}

impl LayerStates {
    pub fn get(&self, l: Layer) -> LayerState {
        match l {
            Layer::Wifi => self.wifi,
            Layer::Router => self.router,
            Layer::Provider => self.provider,
            Layer::Internet => self.internet,
            Layer::Dns => self.dns,
        }
    }
    pub fn set(&mut self, l: Layer, s: LayerState) {
        match l {
            Layer::Wifi => self.wifi = s,
            Layer::Router => self.router = s,
            Layer::Provider => self.provider = s,
            Layer::Internet => self.internet = s,
            Layer::Dns => self.dns = s,
        }
    }
}

/// Who is to blame for an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blame {
    /// The computer lost its Wi-Fi / local link.
    Wifi,
    /// Connected, but weak signal caused loss.
    WifiWeak,
    /// The router stopped answering.
    Router,
    /// The line beyond the router went down.
    Provider,
    /// The provider's network could not reach the internet.
    Upstream,
    /// Everything answered but name lookups failed.
    Dns,
    /// Connection was slow; the layer is the first degraded one.
    Slow(Layer),
}

impl Blame {
    pub fn key(self) -> String {
        match self {
            Blame::Wifi => "wifi".into(),
            Blame::WifiWeak => "wifi_weak".into(),
            Blame::Router => "router".into(),
            Blame::Provider => "provider".into(),
            Blame::Upstream => "upstream".into(),
            Blame::Dns => "dns".into(),
            Blame::Slow(l) => format!("slow:{}", l.as_str()),
        }
    }

    pub fn parse(s: &str) -> Option<Blame> {
        Some(match s {
            "wifi" => Blame::Wifi,
            "wifi_weak" => Blame::WifiWeak,
            "router" => Blame::Router,
            "provider" => Blame::Provider,
            "upstream" => Blame::Upstream,
            "dns" => Blame::Dns,
            other => Blame::Slow(Layer::parse(other.strip_prefix("slow:")?)?),
        })
    }

    /// Short label for the "Fault" column.
    pub fn label(self) -> &'static str {
        match self {
            Blame::Wifi | Blame::WifiWeak => "Your Wi-Fi",
            Blame::Router => "Your router",
            Blame::Provider | Blame::Upstream => "Provider",
            Blame::Dns => "DNS",
            Blame::Slow(Layer::Wifi) => "Your Wi-Fi",
            Blame::Slow(Layer::Router) => "Your router",
            Blame::Slow(_) => "Provider",
        }
    }

    /// Is this the provider's responsibility (counts towards the complaint pack)?
    pub fn is_provider(self) -> bool {
        matches!(
            self,
            Blame::Provider | Blame::Upstream | Blame::Slow(Layer::Provider) | Blame::Slow(Layer::Internet)
        )
    }

    /// Is this a full loss of connection (as opposed to slow / weak)?
    pub fn is_outage(self) -> bool {
        matches!(self, Blame::Wifi | Blame::Router | Blame::Provider | Blame::Upstream | Blame::Dns)
    }

    /// "bad" (red) for outages, "warn" (amber) for degradation.
    pub fn severity(self) -> &'static str {
        if self.is_outage() {
            "bad"
        } else {
            "warn"
        }
    }
}

/// A finished (or still open) problem with a blame label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub id: i64,
    pub start: Ts,
    /// None while the event is still happening.
    pub end: Option<Ts>,
    pub blame: Blame,
    /// Layer states at the worst moment, kept as evidence.
    pub states: LayerStates,
    pub notes: Option<String>,
    pub profile_id: i64,
}

impl Event {
    pub fn duration_ms(&self, now: Ts) -> i64 {
        self.end.unwrap_or(now) - self.start
    }
}

/// A run of one state on one layer, used to draw the lanes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Span {
    pub layer: Layer,
    pub start: Ts,
    pub end: Ts,
    pub state: LayerState,
}

/// A stretch when Culprit was not watching (asleep, app closed, away from home).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Gap {
    pub start: Ts,
    pub end: Ts,
    /// "asleep" or "not_running"
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeedTest {
    pub id: i64,
    pub ts: Ts,
    pub down_mbps: f64,
    pub up_mbps: f64,
    pub latency_ms: f64,
    pub bytes_used: i64,
    /// Stopped by the byte cap before the test could settle: "capped estimate".
    pub capped: bool,
    pub backend: String,
    /// "scheduled" or "manual"
    pub trigger: String,
    pub profile_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageBucket {
    /// Start of the bucket.
    pub ts: Ts,
    pub rx_bytes: i64,
    pub tx_bytes: i64,
    pub self_bytes: i64,
}
