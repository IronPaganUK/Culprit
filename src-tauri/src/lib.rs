//! Culprit desktop shell: window, tray / menu-bar icon, popover, notifications
//! and IPC. All monitoring happens in `culprit-core`; this only wires it up.

mod awake;
mod update;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use culprit_core::monitor::{self, Command, MonitorHandle, Status};
use culprit_core::report::{self, Overview};
use culprit_core::settings::{Appearance, Settings};
use culprit_core::types::now_ms;
use culprit_core::{demo, export, Store};
use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, Theme, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::watch;

struct AppState {
    store: Store,
    settings: Arc<RwLock<Settings>>,
    status: watch::Receiver<Status>,
    monitor: Option<MonitorHandle>,
    demo: bool,
    db_path: PathBuf,
}

impl AppState {
    fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_status(state: State<'_, AppState>) -> Status {
    state.status.borrow().clone()
}

#[tauri::command]
fn get_overview(state: State<'_, AppState>, hours: i64) -> Overview {
    let now = now_ms();
    let st = state.status.borrow().clone();
    report::build(&state.store, &state.settings(), &st, now - hours.clamp(1, 24 * 90) * 3_600_000, now)
}

#[derive(Serialize)]
struct AppInfo {
    demo: bool,
    version: &'static str,
    db_path: String,
    os: &'static str,
}

#[tauri::command]
fn get_app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo { demo: state.demo, version: env!("CARGO_PKG_VERSION"), db_path: state.db_path.display().to_string(), os: std::env::consts::OS }
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    let mut s = settings;
    s.interval_secs = s.interval_secs.clamp(2, 30);
    s.guaranteed_mbps = s.guaranteed_mbps.max(0.0);
    state.store.save_settings(&s).map_err(|e| e.to_string())?;
    *state.settings.write().unwrap() = s.clone();
    if !state.demo && !cfg!(debug_assertions) {
        let al = app.autolaunch();
        let _ = if s.launch_at_login { al.enable() } else { al.disable() };
    }
    apply_theme(&app, s.appearance);
    if !state.demo {
        awake::set(s.keep_awake);
    }
    let _ = app.emit("settings", &s);
    Ok(s)
}

#[tauri::command]
fn run_speed_test(state: State<'_, AppState>) -> Result<(), String> {
    match &state.monitor {
        Some(m) => m.cmd.send(Command::RunSpeedTest).map_err(|e| e.to_string()),
        None => Err("Speed tests don\u{2019}t run in demo mode.".into()),
    }
}

#[tauri::command]
fn export_pack(state: State<'_, AppState>, days: i64, dir: String) -> Result<Vec<String>, String> {
    let now = now_ms();
    let st = state.status.borrow().clone();
    let profile = if st.profile_id > 0 { st.profile_id } else { state.store.home_profile_id() };
    let files = export::export_pack(&state.store, &state.settings(), profile, now - days.clamp(1, 90) * 86_400_000, now, &PathBuf::from(dir))
        .map_err(|e| e.to_string())?;
    Ok(files.into_iter().map(|p| p.display().to_string()).collect())
}

#[derive(Serialize)]
struct Activity {
    what: String,
    target: String,
    how_often: String,
}

#[derive(Serialize)]
struct NetworkActivity {
    items: Vec<Activity>,
    today_bytes: i64,
    today: String,
    week: String,
}

/// "About this app's network activity": every outbound check, listed.
#[tauri::command]
fn get_network_activity(state: State<'_, AppState>) -> NetworkActivity {
    let s = state.settings();
    let st = state.status.borrow().clone();
    let every = format!("every {} s", s.interval_secs);
    let mut items = vec![Activity {
        what: "Router check (ping)".into(),
        target: st.gateway.clone().unwrap_or_else(|| "your router".into()),
        how_often: every.clone(),
    }];
    items.push(Activity {
        what: format!("{} check ({})", s.provider(), st.provider_method.clone().unwrap_or_else(|| "ping".into())),
        target: st.provider_hop.clone().unwrap_or_else(|| "not found yet".into()),
        how_often: every.clone(),
    });
    items.push(Activity { what: "Internet check (ping)".into(), target: s.anchors.join(", "), how_often: every.clone() });
    items.push(Activity { what: "Name lookup (DNS)".into(), target: s.dns_hostname.clone(), how_often: "every 30 s".into() });
    items.push(Activity {
        what: "Finding the provider hop (traceroute)".into(),
        target: s.anchors.first().cloned().unwrap_or_default(),
        how_often: "at start-up and when the network changes".into(),
    });
    items.push(Activity {
        what: "Speed test".into(),
        target: "speed.cloudflare.com".into(),
        how_often: match s.data_mode {
            culprit_core::settings::DataMode::Off => "off".into(),
            m => format!("{} a day, up to {} MB each", m.tests_per_day(), m.byte_cap() / 1_000_000),
        },
    });
    items.push(Activity {
        what: "Update check".into(),
        target: "github.com".into(),
        how_often: if s.check_updates { "at start-up and once a day".into() } else { "off".into() },
    });
    let now = now_ms();
    let day0 = now - now % 86_400_000;
    let today_bytes = state.store.self_bytes(day0, now + 60_000);
    NetworkActivity {
        items,
        today_bytes,
        today: report::fmt_bytes(today_bytes),
        week: report::fmt_bytes(state.store.self_bytes(now - 7 * 86_400_000, now + 60_000)),
    }
}

#[tauri::command]
fn show_main(app: AppHandle) {
    show_main_window(&app);
}

#[tauri::command]
fn hide_popover(app: AppHandle) {
    if let Some(w) = app.get_webview_window("popover") {
        let _ = w.hide();
    }
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

// ---------------------------------------------------------------------------
// Window, tray, theme
// ---------------------------------------------------------------------------

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("popover") {
        let _ = w.hide();
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn apply_theme(app: &AppHandle, a: Appearance) {
    let t = match a {
        Appearance::System => None,
        Appearance::Light => Some(Theme::Light),
        Appearance::Dark => Some(Theme::Dark),
    };
    for (_, w) in app.webview_windows() {
        let _ = w.set_theme(t);
    }
}

/// A 32x32 tray icon: a coloured ring with a dot, readable on light and dark bars.
fn tray_icon(level: &str) -> Image<'static> {
    let (r, g, b) = match level {
        "ok" => (0x2f, 0x9f, 0x4e),
        "warn" => (0xe0, 0xa0, 0x20),
        "bad" => (0xe0, 0x45, 0x35),
        _ => (0x8e, 0x90, 0x97),
    };
    let n = 32usize;
    let mut px = vec![0u8; n * n * 4];
    let c = (n as f32 - 1.0) / 2.0;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            // Ring between radius 10.5 and 14.5, solid dot under 6, with 1px soft edges.
            let ring = (1.0 - (d - 14.5).max(0.0)).min(1.0).min((d - 10.5).max(0.0).min(1.0)).max(0.0);
            let dot = (6.0 - d + 0.5).clamp(0.0, 1.0);
            let a = ring.max(dot);
            let i = (y * n + x) * 4;
            px[i] = r;
            px[i + 1] = g;
            px[i + 2] = b;
            px[i + 3] = (a * 255.0) as u8;
        }
    }
    Image::new_owned(px, n as u32, n as u32)
}

fn build_tray(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let status_item = MenuItem::with_id(app, "status", "Starting\u{2026}", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open Culprit", true, None::<&str>)?;
    let speed = MenuItem::with_id(app, "speed", "Run speed test now", true, None::<&str>)?;
    let export = MenuItem::with_id(app, "export", "Export complaint pack\u{2026}", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Culprit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status_item, &PredefinedMenuItem::separator(app)?, &open, &speed, &export, &PredefinedMenuItem::separator(app)?, &quit])?;
    app.manage(TrayMenu(status_item));

    TrayIconBuilder::with_id("main")
        .icon(tray_icon("unknown"))
        .tooltip("Culprit")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show_main_window(app),
            "speed" => {
                let st = app.state::<AppState>();
                if let Some(m) = &st.monitor {
                    let _ = m.cmd.send(Command::RunSpeedTest);
                }
            }
            "export" => {
                show_main_window(app);
                let _ = app.emit("open-export", ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } = e {
                toggle_popover(tray.app_handle(), position);
            }
        })
        .build(app)
}

struct TrayMenu(MenuItem<tauri::Wry>);

const POP_W: f64 = 340.0;
const POP_H: f64 = 214.0;

fn toggle_popover(app: &AppHandle, at: PhysicalPosition<f64>) {
    let Some(w) = app.get_webview_window("popover") else { return };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        return;
    }
    let scale = w.scale_factor().unwrap_or(1.0);
    let (pw, ph) = (POP_W * scale, POP_H * scale);
    let mon = w.current_monitor().ok().flatten().or_else(|| app.primary_monitor().ok().flatten());
    let (mx, my, mw, mh) = mon.map(|m| (m.position().x as f64, m.position().y as f64, m.size().width as f64, m.size().height as f64)).unwrap_or((0.0, 0.0, 1920.0, 1080.0));
    let mut x = at.x - pw / 2.0;
    // Taskbar / menu bar at the top -> open below; otherwise open above the click.
    let mut y = if at.y < my + mh / 2.0 { at.y + 12.0 * scale } else { at.y - ph - 12.0 * scale };
    x = x.clamp(mx + 8.0, mx + mw - pw - 8.0);
    y = y.clamp(my + 8.0, my + mh - ph - 8.0);
    let _ = w.set_position(PhysicalPosition::new(x, y));
    let _ = w.show();
    let _ = w.set_focus();
    let _ = w.emit("popover-shown", ());
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("."))
}

// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let demo_mode = args.iter().any(|a| a == "--demo") || std::env::var("CULPRIT_DEMO").is_ok_and(|v| v == "1");
    let start_hidden = args.iter().any(|a| a == "--minimized");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main_window(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--minimized"])))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Pending::default())
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_overview,
            get_app_info,
            get_settings,
            save_settings,
            run_speed_test,
            export_pack,
            get_network_activity,
            show_main,
            hide_popover,
            quit,
            update::get_update,
            update::check_for_updates,
            update::install_update
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let dir = data_dir(&handle);
            let db_path = dir.join(if demo_mode { "culprit-demo.db" } else { "culprit.db" });
            let store = Store::open(&db_path)?;

            let (status, settings, monitor) = if demo_mode {
                demo::seed(&store, now_ms());
                let (tx, rx) = watch::channel(demo::status(&store, now_ms()));
                let s2 = store.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        tx.send_replace(demo::status(&s2, now_ms()));
                    }
                });
                (rx, Arc::new(RwLock::new(store.settings())), None)
            } else {
                let h = tauri::async_runtime::block_on(async { monitor::start(store.clone()) });
                (h.status.clone(), h.settings.clone(), Some(h))
            };

            // Autostart is on by default; the onboarding asks before it is first enabled.
            // Debug builds never touch it, so `cargo run` can't replace the
            // installed app at login.
            let s = settings.read().unwrap().clone();
            if !demo_mode && !cfg!(debug_assertions) && s.onboarded {
                let al = handle.autolaunch();
                let _ = if s.launch_at_login { al.enable() } else { al.disable() };
            }

            // State must exist before any window loads, or the page's first
            // commands race setup. So: manage first, then create the windows.
            app.manage(AppState { store, settings, status: status.clone(), monitor: monitor.clone(), demo: demo_mode, db_path });

            // Popover window (hidden until the tray icon is clicked).
            let pop =WebviewWindowBuilder::new(app, "popover", WebviewUrl::App("popover.html".into()))
                .title("Culprit")
                .inner_size(POP_W, POP_H)
                .resizable(false)
                .decorations(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .visible(false)
                .focused(true)
                .shadow(true)
                .build()?;
            let pop2 = pop.clone();
            pop.on_window_event(move |e| {
                if let WindowEvent::Focused(false) = e {
                    let _ = pop2.hide();
                }
            });

            // Main window. Closing it hides it; monitoring carries on in the tray.
            let main = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Culprit")
                .inner_size(1180.0, 860.0)
                .min_inner_size(860.0, 560.0)
                .center()
                .visible(!start_hidden)
                .build()?;
            let m2 = main.clone();
            main.on_window_event(move |e| {
                if let WindowEvent::CloseRequested { api, .. } = e {
                    api.prevent_close();
                    let _ = m2.hide();
                }
            });
            apply_theme(&handle, s.appearance);
            if !demo_mode && s.keep_awake {
                awake::set(true);
            }

            let tray = build_tray(&handle)?;
            update::start(handle.clone());

            // Push status to the UI and tray.
            let h2 = handle.clone();
            let mut rx = status;
            tauri::async_runtime::spawn(async move {
                let mut last_level = String::new();
                let mut last_sentence = String::new();
                loop {
                    let st = rx.borrow_and_update().clone();
                    if st.level != last_level {
                        let _ = tray.set_icon(Some(tray_icon(&st.level)));
                        last_level = st.level.clone();
                    }
                    if st.sentence != last_sentence {
                        let _ = tray.set_tooltip(Some(format!("Culprit: {}", st.sentence)));
                        let _ = h2.state::<TrayMenu>().0.set_text(&st.sentence);
                        last_sentence = st.sentence.clone();
                    }
                    let _ = h2.emit("status", &st);
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            });

            // Desktop notifications.
            if let Some(m) = monitor {
                let h3 = handle.clone();
                let mut notices = m.notices.subscribe();
                tauri::async_runtime::spawn(async move {
                    while let Ok(n) = notices.recv().await {
                        let _ = h3.notification().builder().title(&n.title).body(&n.body).show();
                        let _ = h3.emit("event-closed", &n);
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Culprit")
        .run(|_app, e| {
            // Keep running in the tray when every window is closed.
            if let tauri::RunEvent::ExitRequested { api, code, .. } = e {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
