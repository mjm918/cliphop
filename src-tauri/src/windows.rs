//! The app's screen, the paste hint, and the tray icon.
//!
//! Mac and Windows: the screen is a panel that hangs from the tray icon. It
//! opens when the icon is clicked and goes away when you click somewhere
//! else. There is no other window.
//!
//! Linux: trays there do not report clicks or where the icon is, so the
//! screen is a normal window and the tray icon shows a small menu.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, Rect, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::{engine::Engine, state::HudPayload};

pub const MAIN: &str = "main";
pub const HUD: &str = "hud";

/// True where the screen is a panel under the tray icon.
pub const PANEL: bool = cfg!(not(target_os = "linux"));

const MAIN_SIZE: (f64, f64) = (400.0, 620.0);
/// The round corners of the panel on the Mac. The page uses the same number.
#[cfg(target_os = "macos")]
const PANEL_RADIUS: f64 = 16.0;
/// How long the panel takes to fade in and out (Mac).
const FADE_IN: Duration = Duration::from_millis(160);
const FADE_OUT: Duration = Duration::from_millis(120);
/// Bigger than the hint itself, to leave room for its shadow.
const HUD_SIZE: (f64, f64) = (520.0, 110.0);
/// How long the hint stays up, with its fade in and out.
const HUD_TIME: Duration = Duration::from_millis(2600);

/// Where the panel hangs from: the tray icon's box, in screen pixels
/// (x, y, width, height).
static ANCHOR: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);
/// Set when the tray icon was just clicked: the click said where the icon is,
/// so there is no need to ask.
static CLICKED: AtomicBool = AtomicBool::new(false);
/// When the panel last closed because it lost focus.
static PANEL_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);
/// Whether the panel is meant to be open. The window itself lags behind by
/// the length of a fade.
static PANEL_OPEN: AtomicBool = AtomicBool::new(false);
/// Counts openings and closings, so the end of an old fade does not hide a
/// panel that was opened again in the meantime.
static PANEL_TURN: AtomicU64 = AtomicU64::new(0);
/// Counts hints, so an old timer does not hide a newer hint.
static HUD_TURN: AtomicU64 = AtomicU64::new(0);

/// Test builds only: set while a script drives the app. The panel then never
/// takes the keyboard from the person at the computer, and stays open when
/// something else is clicked, so it can be looked at.
#[cfg(debug_assertions)]
pub static TEST_RUN: AtomicBool = AtomicBool::new(false);
/// Test builds only: a fixed place for the screen, instead of the tray icon.
#[cfg(debug_assertions)]
pub static TEST_PLACE: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn test_run() -> bool {
    #[cfg(debug_assertions)]
    return TEST_RUN.load(Ordering::SeqCst);
    #[cfg(not(debug_assertions))]
    false
}

fn page() -> WebviewUrl {
    WebviewUrl::App("index.html".into())
}

// ------------------------------------------------------------ main ----

pub fn create_main(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let builder = WebviewWindowBuilder::new(app, MAIN, page())
        .title("ClipHop")
        .inner_size(MAIN_SIZE.0, MAIN_SIZE.1)
        .resizable(false)
        .maximizable(false)
        // No system frame anywhere. The page draws what is needed.
        .decorations(false)
        .transparent(true)
        .shadow(true);

    // Mac and Windows: a panel. It floats over other windows, has no
    // taskbar button, and starts hidden until the tray icon is clicked.
    #[cfg(not(target_os = "linux"))]
    let builder = builder
        .minimizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .visible(false);

    // Linux: a normal window in the middle of the screen.
    #[cfg(target_os = "linux")]
    let builder = builder.center();

    // Mac: real frosted glass with round corners. A click on the panel works
    // even when another app is in front, so "Allow" needs one click, not two.
    #[cfg(target_os = "macos")]
    let builder = {
        use tauri::window::{Effect, EffectState, EffectsBuilder};
        builder.accept_first_mouse(true).effects(
            EffectsBuilder::new()
                .effect(Effect::Popover)
                .state(EffectState::Active)
                .radius(PANEL_RADIUS)
                .build(),
        )
    };

    let window = builder.build()?;
    apply_glass(&window);
    if PANEL {
        float_over_full_screen(&window);
    }
    Ok(window)
}

/// Shows the app's screen and gives it the keyboard.
pub fn show_main(app: &AppHandle) {
    show(app, !test_run());
}

/// Shows the screen when the app opens. The tray icon takes a moment to find
/// its place in the menu bar, and the panel has to wait for that.
pub fn show_at_start(app: &AppHandle) {
    if !PANEL {
        show_main(app);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..40 {
            if tray_box(&app).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        show_main(&app);
    });
}

/// Shows the app's screen without taking the keyboard away from what the
/// person is doing. Used when another computer asks to join.
pub fn show_main_quietly(app: &AppHandle) {
    // Only the Mac can show a window in front without making it the active
    // one. Elsewhere the window has to be made active to be seen at all.
    show(app, cfg!(not(target_os = "macos")) && !test_run());
}

/// Shows the screen on the page where the code is typed.
pub fn show_join(app: &AppHandle) {
    show_main(app);
    let _ = app.emit("open-join", ());
}

fn show(app: &AppHandle, focus: bool) {
    let handle = app.clone();
    // Window work belongs on the main thread, and this is called from others.
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(MAIN) else {
            return;
        };
        if !PANEL {
            let _ = window.unminimize();
            let _ = window.show();
            if focus {
                let _ = window.set_focus();
            }
            return;
        }

        PANEL_TURN.fetch_add(1, Ordering::SeqCst);
        let was_open = PANEL_OPEN.swap(true, Ordering::SeqCst);
        place_panel(&handle, &window);
        if !was_open {
            // The page plays its opening motion. It is told before the
            // window shows: pages do not draw while hidden, so the motion
            // starts with the first frame the person sees.
            let _ = handle.emit("panel-open", ());
            set_alpha(&window, 0.0);
        }
        let _ = window.show();
        if focus {
            let _ = window.set_focus();
        }
        fade(&window, 1.0, FADE_IN);
    });
}

/// Puts the screen away. The session keeps going.
pub fn hide_main(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(MAIN) else {
            return;
        };
        if !PANEL {
            let _ = window.hide();
            return;
        }
        if !PANEL_OPEN.swap(false, Ordering::SeqCst) {
            return;
        }
        let turn = PANEL_TURN.fetch_add(1, Ordering::SeqCst) + 1;
        if !cfg!(target_os = "macos") {
            let _ = window.hide();
            return;
        }
        // Mac: fade out first, then take the window away.
        fade(&window, 0.0, FADE_OUT);
        let later = handle.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FADE_OUT + Duration::from_millis(20)).await;
            let again = later.clone();
            let _ = later.run_on_main_thread(move || {
                if PANEL_TURN.load(Ordering::SeqCst) != turn {
                    return;
                }
                if let Some(window) = again.get_webview_window(MAIN) {
                    let _ = window.hide();
                }
            });
        });
    });
}

/// The tray icon was clicked: open the panel under it, or close it.
fn toggle_panel(app: &AppHandle, tray: Rect) {
    if PANEL_OPEN.load(Ordering::SeqCst) {
        hide_main(app);
        return;
    }
    // Clicking the tray icon while the panel is open first takes focus from
    // it, which closes it. That same click must not open it again.
    let just_closed =
        lock(&PANEL_CLOSED).is_some_and(|at| at.elapsed() < Duration::from_millis(300));
    if just_closed {
        return;
    }
    if let Some(place) = in_pixels(app, tray) {
        *lock(&ANCHOR) = Some(place);
        CLICKED.store(true, Ordering::SeqCst);
    }
    show_main(app);
}

/// A box on the screen in pixels (x, y, width, height). `None` while the
/// tray icon has no place yet.
///
/// A new tray icon first has no size. On the Mac it then gets its size while
/// still sitting at the bottom left corner of the screen, and only after
/// that moves into the menu bar. Nothing in a menu bar is ever at the very
/// left edge (the Apple menu is there), so that is how the middle step is
/// told apart.
fn in_pixels(app: &AppHandle, rect: Rect) -> Option<(f64, f64, f64, f64)> {
    let scale = app
        .get_webview_window(MAIN)
        .and_then(|window| window.scale_factor().ok())
        .unwrap_or(1.0);
    let position = rect.position.to_physical::<f64>(scale);
    let size = rect.size.to_physical::<f64>(scale);
    let sized = size.width > 0.0 && size.height > 0.0;
    let placed = cfg!(not(target_os = "macos")) || position.x != 0.0;
    (sized && placed).then_some((position.x, position.y, size.width, size.height))
}

/// Where the tray icon is now, if it knows.
fn tray_box(app: &AppHandle) -> Option<(f64, f64, f64, f64)> {
    let rect = app.tray_by_id("tray")?.rect().ok()??;
    in_pixels(app, rect)
}

/// Puts the panel next to the tray icon: centred on it, and hanging from the
/// menu bar when the tray is at the top of the screen, or standing on the
/// taskbar when the tray is at the bottom.
fn place_panel(app: &AppHandle, window: &WebviewWindow) {
    #[cfg(debug_assertions)]
    if let Some((x, y)) = *lock(&TEST_PLACE) {
        let _ = window.set_position(tauri::LogicalPosition::new(x, y));
        return;
    }

    // Opened without a click (at the start, or for a join request): ask the
    // tray icon where it is. It may have moved since the last time.
    if !CLICKED.swap(false, Ordering::SeqCst) {
        if let Some(place) = tray_box(app) {
            *lock(&ANCHOR) = Some(place);
        }
    }
    let Ok(size) = window.outer_size() else {
        return;
    };
    let (width, height) = (size.width as f64, size.height as f64);

    let anchor = *lock(&ANCHOR);
    let monitor = anchor
        .and_then(|(x, y, w, h)| {
            app.monitor_from_point(x + w / 2.0, y + h / 2.0)
                .ok()
                .flatten()
        })
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let gap = 6.0 * monitor.scale_factor();
    let area = monitor.work_area();
    let (left, top) = (area.position.x as f64, area.position.y as f64);
    let (right, bottom) = (left + area.size.width as f64, top + area.size.height as f64);

    // Only which half of the screen the icon is in is taken from its height
    // on the screen. The exact number is not always right, and the edge of
    // the free part of the screen is. On the Mac not even that is asked: the
    // menu bar is always at the top.
    let (wanted_x, at_top) = match anchor {
        Some((x, y, w, h)) => {
            let screen_middle = monitor.position().y as f64 + monitor.size().height as f64 / 2.0;
            let at_top = cfg!(target_os = "macos") || y + h / 2.0 < screen_middle;
            (x + w / 2.0 - width / 2.0, at_top)
        }
        // The tray icon did not say where it is: use the corner where the
        // tray lives on this system.
        None => (right, cfg!(target_os = "macos")),
    };
    let px = wanted_x.clamp(left + gap, (right - width - gap).max(left + gap));
    let py = if at_top {
        top + gap
    } else {
        (bottom - height - gap).max(top + gap)
    };
    tracing::debug!(?anchor, place = ?(px, py), "placing the panel");
    let _ = window.set_position(PhysicalPosition::new(px.round() as i32, py.round() as i32));
}

/// The screen lost focus: the person clicked somewhere else.
pub fn main_blurred(app: &AppHandle) {
    if !PANEL || test_run() || !PANEL_OPEN.load(Ordering::SeqCst) {
        return;
    }
    // A computer is waiting for "Allow": keep the question in view.
    if someone_waiting(app) {
        return;
    }
    *lock(&PANEL_CLOSED) = Some(Instant::now());
    hide_main(app);
}

/// The last waiting computer was answered or went away. If the panel was
/// only up to ask the question and nobody is using it, put it away.
pub fn question_done(app: &AppHandle) {
    if !PANEL || test_run() || !PANEL_OPEN.load(Ordering::SeqCst) {
        return;
    }
    let focused = app
        .get_webview_window(MAIN)
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    if !focused && !someone_waiting(app) {
        hide_main(app);
    }
}

fn someone_waiting(app: &AppHandle) -> bool {
    app.try_state::<std::sync::Arc<Engine>>()
        .is_some_and(|engine| engine.has_requests())
}

/// Asks for the person's eye where the app has a taskbar button (Linux): it
/// flashes.
pub fn ask_attention(app: &AppHandle) {
    if PANEL {
        return;
    }
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
}

/// Windows only: frosted glass in the system's light or dark tone. Called
/// again when the system theme changes.
#[cfg(target_os = "windows")]
pub fn apply_glass(window: &WebviewWindow) {
    use tauri::{
        Theme,
        window::{Color, Effect, EffectsBuilder},
    };
    let tint = match window.theme() {
        Ok(Theme::Dark) => Color(40, 40, 42, 190),
        _ => Color(246, 246, 248, 190),
    };
    let _ = window.set_effects(
        EffectsBuilder::new()
            .effect(Effect::Acrylic)
            .color(tint)
            .build(),
    );
}

#[cfg(not(target_os = "windows"))]
pub fn apply_glass(_window: &WebviewWindow) {}

/// Mac only: how see-through the whole window is, glass and shadow included.
#[cfg(target_os = "macos")]
fn set_alpha(window: &WebviewWindow, alpha: f64) {
    if let Some(ns_window) = ns_window(window) {
        ns_window.setAlphaValue(alpha);
    }
}

#[cfg(not(target_os = "macos"))]
fn set_alpha(_window: &WebviewWindow, _alpha: f64) {}

/// Mac only: fades the whole window to `alpha`. Must run on the main thread.
#[cfg(target_os = "macos")]
fn fade(window: &WebviewWindow, alpha: f64, time: Duration) {
    use objc2_app_kit::{NSAnimatablePropertyContainer, NSAnimationContext};

    let Some(ns_window) = ns_window(window) else {
        return;
    };
    NSAnimationContext::beginGrouping();
    NSAnimationContext::currentContext().setDuration(time.as_secs_f64());
    ns_window.animator().setAlphaValue(alpha);
    NSAnimationContext::endGrouping();
}

#[cfg(not(target_os = "macos"))]
fn fade(_window: &WebviewWindow, _alpha: f64, _time: Duration) {}

/// Mac only: the system's own window behind a Tauri window.
#[cfg(target_os = "macos")]
fn ns_window(window: &WebviewWindow) -> Option<&objc2_app_kit::NSWindow> {
    let pointer = window.ns_window().ok()?;
    // SAFETY: Tauri hands out a valid pointer to its own live NSWindow, which
    // lives as long as the Tauri window borrowed here. Every caller runs on
    // the main thread, where AppKit objects may be used.
    Some(unsafe { &*(pointer as *const objc2_app_kit::NSWindow) })
}

// ------------------------------------------------------------- hud ----

/// The "Copied from …" hint. It never takes focus and clicks pass through it.
pub fn create_hud(app: &AppHandle) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, HUD, page())
        .title("ClipHop")
        .inner_size(HUD_SIZE.0, HUD_SIZE.1)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()?;
    let _ = window.set_ignore_cursor_events(true);
    float_over_full_screen(&window);
    Ok(())
}

/// Mac only: lets a small window show on top of another app that fills the
/// whole screen. Without this the hint would be hidden exactly when it is
/// needed. Must run on the main thread (window setup does).
#[cfg(target_os = "macos")]
fn float_over_full_screen(window: &WebviewWindow) {
    use objc2_app_kit::NSWindowCollectionBehavior;
    /// The level the system's own status items float at.
    const STATUS_LEVEL: isize = 25;

    let Some(ns_window) = ns_window(window) else {
        return;
    };
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    ns_window.setLevel(STATUS_LEVEL);
}

#[cfg(not(target_os = "macos"))]
fn float_over_full_screen(_window: &WebviewWindow) {}

/// Shows the hint at the bottom middle of the screen the pointer is on.
pub fn show_hud(app: &AppHandle, text: String) {
    let Some(window) = app.get_webview_window(HUD) else {
        return;
    };
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let area = monitor.work_area();
        let (width, height) = (HUD_SIZE.0 * scale, HUD_SIZE.1 * scale);
        let x = area.position.x as f64 + (area.size.width as f64 - width) / 2.0;
        let y = area.position.y as f64 + area.size.height as f64 - height - 24.0 * scale;
        let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
    }
    let _ = window.show();
    // Sent to every window: a message aimed at one window by name does not
    // reach a page that listens the plain way. Only the hint page listens.
    let _ = app.emit("hud", HudPayload { text });

    let turn = HUD_TURN.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(HUD_TIME).await;
        if HUD_TURN.load(Ordering::SeqCst) == turn {
            if let Some(window) = app.get_webview_window(HUD) {
                let _ = window.hide();
            }
        }
    });
}

// ------------------------------------------------------------ tray ----

pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open ClipHop", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit ClipHop", true, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &line, &quit])?;

    let builder = TrayIconBuilder::with_id("tray")
        .tooltip("ClipHop")
        .menu(&menu)
        // Left click opens the panel; the menu is on right click. Linux
        // has no click events, so there the menu opens on any click.
        .show_menu_on_left_click(cfg!(target_os = "linux"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                toggle_panel(tray.app_handle(), rect);
            }
        });

    // Mac menu bar icons are one-colour shapes the system tints itself.
    #[cfg(target_os = "macos")]
    let builder = builder.icon_templated(tray_glyph());
    #[cfg(not(target_os = "macos"))]
    let builder = match app.default_window_icon() {
        Some(icon) => builder.icon(icon.clone()),
        None => builder.icon(tray_glyph()),
    };

    builder.build(app)?;
    Ok(())
}

/// Draws the ClipHop mark, two overlapping rounded squares, as a one-colour
/// picture with soft edges.
fn tray_glyph() -> Image<'static> {
    const SIDE: usize = 44;
    // The mark is designed on a 16 by 16 grid.
    let unit = SIDE as f32 / 16.0;
    let half_stroke = 0.75;
    let gap = 0.9;

    // Distance from a point to the edge of a rounded square (below zero inside).
    let square = |px: f32, py: f32, cx: f32, cy: f32| {
        let (half, radius) = (4.0_f32, 2.2_f32);
        let qx = (px - cx).abs() - (half - radius);
        let qy = (py - cy).abs() - (half - radius);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        outside + qx.max(qy).min(0.0) - radius
    };
    // How much of a pixel a line of the given half width covers.
    let cover =
        |distance: f32, half_width: f32| (0.5 - (distance - half_width) * unit).clamp(0.0, 1.0);

    let mut rgba = vec![0u8; SIDE * SIDE * 4];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let px = (x as f32 + 0.5) / unit;
            let py = (y as f32 + 0.5) / unit;
            let back = square(px, py, 6.0, 6.0);
            let front = square(px, py, 10.0, 10.0);
            // The back square is cut away where the front one sits on it.
            let hidden = cover(front, half_stroke + gap);
            let back_line = cover(back.abs(), half_stroke) * (1.0 - hidden);
            let front_line = cover(front.abs(), half_stroke);
            let alpha = back_line.max(front_line);
            rgba[(y * SIDE + x) * 4 + 3] = (alpha * 255.0).round() as u8;
        }
    }
    Image::new_owned(rgba, SIDE as u32, SIDE as u32)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
