//! Update checks against the latest GitHub release. Culprit asks before it
//! installs anything; the user can skip a version or turn checks off.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;

const RELEASES: &str = "https://github.com/IronPaganUK/Culprit/releases";

#[derive(Default)]
pub struct Pending {
    update: Mutex<Option<Update>>,
    notified: Mutex<String>,
}

#[derive(Clone, Serialize)]
pub struct UpdateInfo {
    version: String,
    current: String,
    /// Release page, for "What's new" and for installs that can't update themselves.
    url: String,
    /// False for Linux .deb/.rpm installs: only the AppImage can replace itself.
    can_install: bool,
}

fn info(u: &Update) -> UpdateInfo {
    UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        url: format!("{RELEASES}/tag/v{}", u.version),
        can_install: !cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some(),
    }
}

/// Updates only make sense for an installed release build.
fn supported(app: &AppHandle) -> bool {
    !cfg!(debug_assertions) && !app.state::<AppState>().demo
}

async fn fetch(app: &AppHandle) -> Result<Option<Update>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    updater.check().await.map_err(|e| e.to_string())
}

/// Look for a newer version and, unless it was skipped, tell the window (and
/// the user, if the window is closed) about it.
async fn check_and_announce(app: &AppHandle) {
    let Ok(Some(u)) = fetch(app).await else { return };
    let skipped = app.state::<AppState>().settings().skipped_version;
    if u.version == skipped {
        return;
    }
    let i = info(&u);
    let pending = app.state::<Pending>();
    *pending.update.lock().unwrap() = Some(u);
    let _ = app.emit("update-available", &i);

    let hidden = app.get_webview_window("main").map(|w| !w.is_visible().unwrap_or(false)).unwrap_or(true);
    let mut notified = pending.notified.lock().unwrap();
    if hidden && *notified != i.version {
        *notified = i.version.clone();
        let _ = app
            .notification()
            .builder()
            .title(format!("Culprit {} is available", i.version))
            .body("Open Culprit to update.")
            .show();
    }
}

/// Background loop: first check shortly after start-up, then once a day.
pub fn start(app: AppHandle) {
    if !supported(&app) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            if app.state::<AppState>().settings().check_updates {
                check_and_announce(&app).await;
            }
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        }
    });
}

/// An update found earlier, if any (for a window that loaded after the event).
#[tauri::command]
pub fn get_update(app: AppHandle) -> Option<UpdateInfo> {
    let skipped = app.state::<AppState>().settings().skipped_version;
    app.state::<Pending>().update.lock().unwrap().as_ref().filter(|u| u.version != skipped).map(info)
}

/// "Check now" in Settings. Ignores a skipped version, since the user asked.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    if !supported(&app) {
        return Err("Updates aren\u{2019}t available in this build.".into());
    }
    let u = fetch(&app).await?;
    let i = u.as_ref().map(info);
    *app.state::<Pending>().update.lock().unwrap() = u;
    Ok(i)
}

#[derive(Clone, Serialize)]
struct Progress {
    done: u64,
    total: Option<u64>,
}

/// Download, check the signature, install and restart. On Windows the
/// installer closes Culprit itself and opens it again when it's finished.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let Some(u) = app.state::<Pending>().update.lock().unwrap().clone() else {
        return Err("There\u{2019}s no update to install.".into());
    };
    let mut done = 0u64;
    let a2 = app.clone();
    u.download_and_install(
        move |n, total| {
            done += n as u64;
            let _ = a2.emit("update-progress", Progress { done, total });
        },
        || {},
    )
    .await
    .map_err(|e| e.to_string())?;
    app.restart();
}
