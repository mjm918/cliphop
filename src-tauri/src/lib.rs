//! ClipHop desktop app: the windows, the tray, and the commands the pages call.

mod clipboard;
#[cfg(debug_assertions)]
mod devtools;
mod engine;
mod state;
mod windows;

use std::{sync::Arc, time::Duration};

use engine::Engine;
use state::UiState;
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};

type Shared<'a> = State<'a, Arc<Engine>>;

/// Test builds only: a name that gives this copy of the app its own files,
/// so two copies can run side by side on one computer.
pub(crate) fn profile() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("CLIPHOP_PROFILE")
            .ok()
            .filter(|name| !name.is_empty())
    } else {
        None
    }
}

fn message(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[tauri::command]
fn get_state(engine: Shared<'_>) -> UiState {
    engine.snapshot()
}

#[tauri::command]
async fn start_session(engine: Shared<'_>) -> Result<(), String> {
    engine.start().await.map_err(message)
}

#[tauri::command]
async fn join_session(engine: Shared<'_>, code: String) -> Result<(), String> {
    engine.join(&code).await.map_err(message)
}

#[tauri::command]
async fn end_session(engine: Shared<'_>) -> Result<(), String> {
    engine.end().await;
    Ok(())
}

#[tauri::command]
fn answer_join(engine: Shared<'_>, id: String, allow: bool) {
    engine.answer_join(&id, allow);
}

#[tauri::command]
fn set_sharing(engine: Shared<'_>, on: bool) {
    engine.set_sharing(on);
}

#[tauri::command]
fn clear_notice(engine: Shared<'_>) {
    engine.clear_notice();
}

#[tauri::command]
async fn copy_code(engine: Shared<'_>) -> Result<(), String> {
    engine.copy_code().await.map_err(message)
}

#[tauri::command]
async fn send_waiting(engine: Shared<'_>, id: String) -> Result<(), String> {
    engine.send_waiting(&id).await.map_err(message)
}

/// Brings up the main window. With `join`, it opens on the screen where the
/// code is typed.
#[tauri::command]
fn show_main(app: AppHandle, join: Option<bool>) {
    windows::hide_popover(&app);
    if join == Some(true) {
        windows::show_join(&app);
    } else {
        windows::show_main(&app);
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn popover_height(app: AppHandle, height: f64) {
    windows::resize_popover(&app, height);
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // The local-network lookup complains several times a second
                // on networks that do not allow it. That is harmless noise.
                .unwrap_or_else(|_| {
                    "warn,swarm_discovery=error,cliphop_lib=info,cliphop_core=info".into()
                }),
        )
        .with_writer(std::io::stderr)
        .init();

    let mut builder = tauri::Builder::default();
    if profile().is_none() {
        // Opening the app a second time brings the first one forward.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            windows::show_main(app);
        }));
    }

    let app = builder
        .invoke_handler(tauri::generate_handler![
            get_state,
            start_session,
            join_session,
            end_session,
            answer_join,
            set_sharing,
            clear_notice,
            copy_code,
            send_waiting,
            show_main,
            quit_app,
            popover_height,
        ])
        .on_window_event(|window, event| match (window.label(), event) {
            // Closing the window keeps the session going in the tray.
            (windows::MAIN, WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let _ = window.hide();
            }
            (windows::POPOVER | windows::HUD, WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
            }
            (windows::POPOVER, WindowEvent::Focused(false)) => windows::popover_blurred(window),
            (windows::MAIN | windows::POPOVER, WindowEvent::ThemeChanged(_)) => {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    windows::apply_glass(&webview);
                }
            }
            _ => {}
        })
        .setup(|app| {
            // Mac: the app lives in the menu bar, with no Dock icon. The
            // packaged app says so in its Info.plist too, so the icon never
            // even flashes; this covers runs that are not packaged.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let engine = Engine::new(handle.clone(), engine::dirs(&handle)?);
            app.manage(engine.clone());

            windows::create_main(&handle)?;
            windows::create_popover(&handle)?;
            windows::create_hud(&handle)?;
            windows::create_tray(&handle)?;

            // Every copy on this computer lands here.
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            clipboard::start_watcher(tx);
            let watcher_engine = engine.clone();
            tauri::async_runtime::spawn(async move {
                while rx.recv().await.is_some() {
                    watcher_engine.on_clipboard_change().await;
                }
            });

            // Being told to stop by the system (log out, shut down) is a normal
            // quit, so the other computers still get told.
            #[cfg(unix)]
            {
                let quitter = handle.clone();
                tauri::async_runtime::spawn(async move {
                    use tokio::signal::unix::{SignalKind, signal};
                    let (Ok(mut stop), Ok(mut interrupt)) = (
                        signal(SignalKind::terminate()),
                        signal(SignalKind::interrupt()),
                    ) else {
                        return;
                    };
                    tokio::select! {
                        _ = stop.recv() => {}
                        _ = interrupt.recv() => {}
                    }
                    quitter.exit(0);
                });
            }

            #[cfg(debug_assertions)]
            devtools::start(engine, handle.clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("ClipHop could not start");

    app.run(|app, event| match event {
        // An app with no Dock icon is not brought forward by the system when
        // it opens, so it does that itself.
        RunEvent::Ready => windows::show_main(app),
        // Mac: opening the app again while it runs brings the window back.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => windows::show_main(app),
        // No window is ever really closed, but if the system asks: stay in the tray.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // Quitting: tell the other computers before going.
        RunEvent::Exit => {
            let engine = app.state::<Arc<Engine>>().inner().clone();
            tauri::async_runtime::block_on(async move {
                let _ = tokio::time::timeout(Duration::from_millis(1500), engine.end()).await;
            });
        }
        _ => {}
    });
}
