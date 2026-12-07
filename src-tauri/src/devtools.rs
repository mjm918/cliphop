//! Test builds only. Lets a script drive the app with no clicking, so two
//! copies can be checked against each other on one computer:
//!
//! - `CLIPHOP_AUTO=host` starts a session as soon as the app opens.
//! - `CLIPHOP_AUTO=join:<code>` joins one.
//! - `CLIPHOP_AUTO=idle` does nothing at the start.
//! - `CLIPHOP_AUTO_ALLOW=1` answers "Allow" to every join request.
//! - `CLIPHOP_AUTO_DIR=<folder>`: making an empty file there named `allow`,
//!   `main`, `join` or `hide` allows the waiting computers, shows the app's
//!   screen, shows it on the code entry page, or puts it away. The file is
//!   removed once acted on.
//! - `CLIPHOP_AUTO_POS=<x>,<y>` puts the screen there instead of under the
//!   tray icon, so two copies do not sit on top of each other.
//!
//! With `CLIPHOP_AUTO` set, every change of state is printed as one line
//! starting with `AUTO`. The screen then never takes the keyboard, and stays
//! open when something else is clicked, so a script can look at it while the
//! person at the computer keeps working. `CLIPHOP_AUTO_PANEL=real` turns
//! that off again, to check how the panel behaves for real.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tauri::AppHandle;

use crate::{engine::Engine, windows};

pub fn start(engine: Arc<Engine>, app: AppHandle) {
    let Ok(auto) = std::env::var("CLIPHOP_AUTO") else {
        return;
    };
    let allow = std::env::var("CLIPHOP_AUTO_ALLOW").is_ok_and(|v| v == "1");
    let orders = std::env::var("CLIPHOP_AUTO_DIR").ok().map(PathBuf::from);

    let real_panel = std::env::var("CLIPHOP_AUTO_PANEL").is_ok_and(|v| v == "real");
    windows::TEST_RUN.store(!real_panel, Ordering::SeqCst);
    if let Some((Ok(x), Ok(y))) = std::env::var("CLIPHOP_AUTO_POS").ok().and_then(|v| {
        v.split_once(',')
            .map(|(x, y)| (x.parse::<f64>(), y.parse::<f64>()))
    }) {
        *windows::TEST_PLACE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((x, y));
    }

    let driver = engine.clone();
    tauri::async_runtime::spawn(async move {
        let result = match auto.as_str() {
            "idle" => Ok(()),
            "host" => driver.start().await,
            other => match other.strip_prefix("join:") {
                Some(code) => driver.join(code).await,
                None => Ok(()),
            },
        };
        if let Err(e) = result {
            eprintln!("AUTO error {e:#}");
        }
    });

    tauri::async_runtime::spawn(async move {
        let mut last = String::new();
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let ui = engine.snapshot();

            // An order is an empty file with the order's name.
            let ordered = |name: &str| {
                orders
                    .as_ref()
                    .is_some_and(|dir| std::fs::remove_file(dir.join(name)).is_ok())
            };
            if allow || ordered("allow") {
                for request in &ui.requests {
                    eprintln!("AUTO allow {}", request.name);
                    engine.answer_join(&request.id, true);
                }
            }
            if ordered("main") {
                windows::show_main(&app);
            }
            if ordered("join") {
                windows::show_join(&app);
            }
            if ordered("hide") {
                windows::hide_main(&app);
            }

            let devices: Vec<String> = ui
                .devices
                .iter()
                .map(|d| format!("{}{}", d.name, if d.online { "" } else { "(off)" }))
                .collect();
            let clips: Vec<String> = ui
                .clips
                .iter()
                .map(|c| {
                    format!(
                        "{:?}/{:?}/{}{}",
                        c.kind,
                        c.status,
                        c.title,
                        if c.on_clipboard { "/on-clipboard" } else { "" }
                    )
                })
                .collect();
            let line = format!(
                "phase={:?} code={} devices={:?} requests={} clips={:?} notice={:?}",
                ui.phase,
                ui.code.as_deref().unwrap_or("-"),
                devices,
                ui.requests.len(),
                clips,
                ui.notice
            );
            if line != last {
                eprintln!("AUTO {line}");
                last = line;
            }
        }
    });
}
