mod hotkey;
mod windows;

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use hotkey::Command;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFType};
use windows::Window;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

struct Switcher {
    open: bool,
    windows: Vec<Window>,
    selected: Option<usize>,
}

thread_local! {
    static SWITCHER: RefCell<Switcher> = const {
        RefCell::new(Switcher {
            open: false,
            windows: Vec::new(),
            selected: None,
        })
    };
}

fn main() {
    init_log();
    log("startup");

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
        log("activation policy: accessory failed");
    }

    let trusted = prompt_trust();
    log(format!(
        "trust state: {}",
        if trusted { "trusted" } else { "untrusted" }
    ));
    if trusted {
        hotkey::start();
    } else {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(1));
            // SAFETY: AXIsProcessTrusted has no preconditions.
            if unsafe { AXIsProcessTrusted() } {
                log("trust state: trusted");
                hotkey::start();
                break;
            }
        });
    }

    app.run();
}

fn init_log() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let directory = PathBuf::from(home).join("Library/Logs/rustab");
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(file) = File::create(directory.join("rustab.log")) {
        let _ = LOG.set(Mutex::new(file));
    }
}

pub(crate) fn log(message: impl AsRef<str>) {
    if let Some(log) = LOG.get()
        && let Ok(mut file) = log.lock()
    {
        let _ = writeln!(file, "{}", message.as_ref());
    }
}

fn prompt_trust() -> bool {
    // SAFETY: kAXTrustedCheckOptionPrompt is an immutable CFString static.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let keys: [&CFType; 1] = [prompt_key];
    let values: [&CFType; 1] = [CFBoolean::new(true)];
    let options = CFDictionary::<CFType, CFType>::from_slices(&keys, &values);
    // SAFETY: options is a valid CFDictionary with the documented prompt key.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

pub(crate) fn dispatch(command: Command) {
    SWITCHER.with(|state| {
        let mut state = state.borrow_mut();
        match command {
            Command::Next | Command::Prev => {
                let forward = matches!(command, Command::Next);
                if state.open {
                    state.selected = state.selected.and_then(|selected| {
                        if forward {
                            windows::next(state.windows.len(), selected)
                        } else {
                            windows::prev(state.windows.len(), selected)
                        }
                    });
                } else {
                    state.open = true;
                    let start = Instant::now();
                    let list = windows::list();
                    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                    log(format!(
                        "list count={} elapsed_ms={elapsed_ms:.2}",
                        list.len()
                    ));
                    state.selected = windows::initial_selection(list.len(), forward);
                    state.windows = list;
                }
            }
            Command::Commit => {
                if let Some(selected) = state.selected.take()
                    && let Some(window) = state.windows.get(selected)
                    && let Err((step, error)) = windows::focus(window)
                {
                    log(format!("focus error step={step} code={}", error.0));
                }
                state.open = false;
                state.windows.clear();
            }
            Command::Cancel => {
                state.open = false;
                state.selected = None;
                state.windows.clear();
            }
        }
    });
}
