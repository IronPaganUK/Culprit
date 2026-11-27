//! Culprit core: layered connection monitoring, the verdict engine, storage
//! and complaint-pack export. The desktop app and the CLI are thin shells over this.

pub mod demo;
pub mod export;
pub mod monitor;
pub mod netinfo;
pub mod probe;
pub mod report;
pub mod settings;
pub mod speedtest;
pub mod store;
pub mod types;
pub mod verdict;

pub use monitor::{MonitorHandle, Status};
pub use settings::Settings;
pub use store::Store;
