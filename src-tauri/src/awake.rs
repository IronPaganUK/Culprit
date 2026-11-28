//! Optionally stop the computer going to sleep on its own, so Culprit can
//! keep watching. Closing a laptop lid or choosing Sleep still sleeps it.

use std::sync::Mutex;

#[cfg(windows)]
mod imp {
    use std::sync::mpsc::{channel, Sender};
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

    // The request belongs to the thread that made it, so one long-lived thread owns it.
    fn worker() -> &'static Sender<bool> {
        static TX: OnceLock<Sender<bool>> = OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = channel::<bool>();
            std::thread::Builder::new()
                .name("keep-awake".into())
                .spawn(move || {
                    for on in rx {
                        unsafe {
                            SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
                        }
                    }
                })
                .expect("keep-awake thread");
            tx
        })
    }

    pub fn set(on: bool) {
        let _ = worker().send(on);
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Mutex;
    use std::process::{Child, Command};

    static CHILD: Mutex<Option<Child>> = Mutex::new(None);

    pub fn set(on: bool) {
        let mut c = CHILD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = c.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if !on {
            return;
        }
        let pid = std::process::id().to_string();
        let spawned = if cfg!(target_os = "macos") {
            // Ends by itself if Culprit exits.
            Command::new("caffeinate").args(["-i", "-w", &pid]).spawn()
        } else {
            Command::new("systemd-inhibit")
                .args(["--what=idle:sleep", "--who=Culprit", "--why=Watching your connection", "--mode=block", "sleep", "infinity"])
                .spawn()
        };
        *c = spawned.ok();
    }
}

static LAST: Mutex<Option<bool>> = Mutex::new(None);

/// Turn keep-awake on or off. Does nothing if it's already in that state.
pub fn set(on: bool) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != Some(on) {
        imp::set(on);
        *last = Some(on);
    }
}
