use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataMode {
    /// 2 tests a day, ~25 MB each.
    Light,
    /// 4 tests a day, ~100 MB each.
    Standard,
    /// No speed tests.
    Off,
}

impl DataMode {
    pub fn tests_per_day(self) -> u32 {
        match self {
            DataMode::Light => 2,
            DataMode::Standard => 4,
            DataMode::Off => 0,
        }
    }
    pub fn byte_cap(self) -> u64 {
        match self {
            DataMode::Light => 25_000_000,
            DataMode::Standard => 100_000_000,
            DataMode::Off => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub onboarded: bool,
    /// e.g. "BT"
    pub provider_name: String,
    /// e.g. "BT Full Fibre 500"
    pub plan_name: String,
    /// Minimum guaranteed download speed in Mbps (0 = not set).
    pub guaranteed_mbps: f64,
    pub data_mode: DataMode,
    /// Check interval, 2-30 s.
    pub interval_secs: u64,
    pub notifications: bool,
    pub launch_at_login: bool,
    /// Stop the computer going to sleep on its own, so monitoring carries on.
    pub keep_awake: bool,
    pub appearance: Appearance,
    /// Check GitHub for a newer version at start-up and once a day.
    pub check_updates: bool,
    /// A version the user chose to skip ("" = none).
    pub skipped_version: String,
    pub anchors: Vec<String>,
    pub dns_hostname: String,
    // Optional complaint-pack details. Stored locally, only written into exports.
    pub your_name: String,
    pub account_ref: String,
    pub address: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            onboarded: false,
            provider_name: String::new(),
            plan_name: String::new(),
            guaranteed_mbps: 0.0,
            data_mode: DataMode::Standard,
            interval_secs: 5,
            notifications: true,
            launch_at_login: true,
            keep_awake: false,
            appearance: Appearance::System,
            check_updates: true,
            skipped_version: String::new(),
            anchors: vec!["1.1.1.1".into(), "8.8.8.8".into(), "9.9.9.9".into()],
            dns_hostname: "www.wikipedia.org".into(),
            your_name: String::new(),
            account_ref: String::new(),
            address: String::new(),
        }
    }
}

impl Settings {
    pub fn interval_ms(&self) -> i64 {
        (self.interval_secs.clamp(2, 30) * 1000) as i64
    }
    /// Provider name for sentences, falling back to "your provider".
    pub fn provider(&self) -> String {
        let p = self.provider_name.trim();
        if p.is_empty() {
            "your provider".into()
        } else {
            p.into()
        }
    }
}
