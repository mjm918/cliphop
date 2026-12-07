//! The three windows (main, tray popover, paste hint) and the tray icon.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Rect, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window,
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::state::HudPayload;

pub const MAIN: &str = "main";
pub const POPOVER: &str = "popover";
pub const HUD: &str = "hud";

const MAIN_SIZE: (f64, f64) = (400.0, 620.0);
const POPOVER_WIDTH: f64 = 320.0;
const POPOVER_START_HEIGHT: f64 = 200.0;
/// Bigger than the hint itself, to leave room for its shadow.
const HUD_SIZE: (f64, f64) = (520.0, 110.0);
/// How long the hint stays up, with its fade in and out.
const HUD_TIME: Duration = Duration::from_millis(2600);

/// Where the popover hangs from: the tray icon's box, in screen pixels
/// (x, y, width, height).
static ANCHOR: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);
/// When the popover last closed because it lost focus.
static POPOVER_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);
/// Counts hints, so an old timer does not hide a newer hint.
static HUD_TURN: AtomicU64 = AtomicU64::new(0);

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
        .center();

    // Mac: real title bar buttons over our own toolbar, and real frosted glass.
    #[cfg(target_os = "macos")]
    let builder = {
        use tauri::{
            LogicalPosition, TitleBarStyle,
            window::{Effect, EffectState, EffectsBuilder},
        };
        builder
            .title_bar_style(TitleBarStyle::Overlay)
            .hidden_title(true)
            // Measured on a real window: the middle of the buttons lands 2
            // points above the second number. Our toolbar is 52 points tall,
            // so 28 puts them on its middle line (26), level with the title.
            .traffic_light_position(LogicalPosition::new(18.0, 28.0))
            .transparent(true)
            .effects(
                EffectsBuilder::new()
                    .effect(Effect::Sidebar)
                    .state(EffectState::Active)
                    .build(),
            )
    };

    // Windows and Linux: no system frame. The page draws the same toolbar.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.decorations(false).transparent(true).shadow(true);

    // Windows: the app lives in the tray, so no taskbar button. Linux keeps
    // its button: some Linux desktops show no tray at all.
    #[cfg(target_os = "windows")]
    let builder = builder.skip_taskbar(true);

    let window = builder.build()?;
    apply_glass(&window);
    Ok(window)
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Brings up the main window on the screen where the code is typed.
pub fn show_join(app: &AppHandle) {
    show_main(app);
    let _ = app.emit("open-join", ());
}

/// Asks for the person's eye when the window cannot come to the front by
/// itself. Where the app has a taskbar button (Linux), it flashes.
pub fn ask_attention(app: &AppHandle) {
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

// --------------------------------------------------------- popover ----

/// The small panel under the tray icon. Linux trays do not report clicks, so
/// there the tray shows a plain menu and this is not made.
pub fn create_popover(app: &AppHandle) -> tauri::Result<()> {
    if cfg!(target_os = "linux") {
        return Ok(());
    }
    let builder = WebviewWindowBuilder::new(app, POPOVER, page())
        .title("ClipHop")
        .inner_size(POPOVER_WIDTH, POPOVER_START_HEIGHT)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .visible(false);

    #[cfg(target_os = "macos")]
    let builder = {
        use tauri::window::{Effect, EffectState, EffectsBuilder};
        builder.effects(
            EffectsBuilder::new()
                .effect(Effect::Popover)
                .state(EffectState::Active)
                .radius(16.0)
                .build(),
        )
    };

    let window = builder.build()?;
    apply_glass(&window);
    float_over_full_screen(&window);
    Ok(())
}

/// Opens the popover under the tray icon, or closes it if it is open.
fn toggle_popover(app: &AppHandle, tray: Rect) {
    let Some(window) = app.get_webview_window(POPOVER) else {
        show_main(app);
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        return;
    }
    // Clicking the tray icon while the popover is open first takes focus from
    // it, which closes it. That same click must not open it again.
    let just_closed =
        lock(&POPOVER_CLOSED).is_some_and(|at| at.elapsed() < Duration::from_millis(300));
    if just_closed {
        return;
    }

    let scale = window.scale_factor().unwrap_or(1.0);
    let position = tray.position.to_physical::<f64>(scale);
    let size = tray.size.to_physical::<f64>(scale);
    *lock(&ANCHOR) = Some((position.x, position.y, size.width, size.height));
    place_popover(app, &window);
    let _ = window.show();
    let _ = window.set_focus();
}

/// Test builds only: set while a test holds the popover open, so that it
/// stays up even though the app was not clicked and has no focus.
#[cfg(debug_assertions)]
static POPOVER_PINNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test builds only: opens the popover as if the tray icon was clicked, and
/// keeps it open until this is called again.
#[cfg(debug_assertions)]
pub fn open_popover_at_tray(app: &AppHandle) {
    let pinned = !POPOVER_PINNED.fetch_xor(true, Ordering::SeqCst);
    if !pinned {
        hide_popover(app);
        return;
    }
    if let Some(tray) = app.tray_by_id("tray") {
        if let Ok(Some(rect)) = tray.rect() {
            toggle_popover(app, rect);
        }
    }
}

/// Puts the popover next to the tray icon: under it when the tray is at the
/// top of the screen, above it when the tray is at the bottom.
fn place_popover(app: &AppHandle, window: &WebviewWindow) {
    let Some((x, y, w, h)) = *lock(&ANCHOR) else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let (width, height) = (size.width as f64, size.height as f64);
    let centre = (x + w / 2.0, y + h / 2.0);
    let monitor = app
        .monitor_from_point(centre.0, centre.1)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let gap = 6.0 * monitor.scale_factor();
    let area = monitor.work_area();
    let (left, top) = (area.position.x as f64, area.position.y as f64);
    let (right, bottom) = (left + area.size.width as f64, top + area.size.height as f64);

    let screen_middle = monitor.position().y as f64 + monitor.size().height as f64 / 2.0;
    let wanted_y = if centre.1 < screen_middle {
        y + h + gap
    } else {
        y - height - gap
    };
    let px = (centre.0 - width / 2.0).clamp(left + gap, (right - width - gap).max(left + gap));
    let py = wanted_y.clamp(top + gap, (bottom - height - gap).max(top + gap));
    let _ = window.set_position(PhysicalPosition::new(px.round() as i32, py.round() as i32));
}

/// The page tells us how tall its content is.
pub fn resize_popover(app: &AppHandle, height: f64) {
    let Some(window) = app.get_webview_window(POPOVER) else {
        return;
    };
    let height = height.clamp(80.0, 640.0);
    let _ = window.set_size(LogicalSize::new(POPOVER_WIDTH, height));
    if window.is_visible().unwrap_or(false) {
        place_popover(app, &window);
    }
}

pub fn hide_popover(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(POPOVER) {
        let _ = window.hide();
    }
}

/// The popover lost focus: the person clicked somewhere else.
pub fn popover_blurred(window: &Window) {
    #[cfg(debug_assertions)]
    if POPOVER_PINNED.load(Ordering::SeqCst) {
        return;
    }
    if window.is_visible().unwrap_or(false) {
        *lock(&POPOVER_CLOSED) = Some(Instant::now());
        let _ = window.hide();
    }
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
    use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};
    /// The level the system's own status items float at.
    const STATUS_LEVEL: isize = 25;

    let Ok(pointer) = window.ns_window() else {
        return;
    };
    // SAFETY: Tauri hands out a valid pointer to its own live NSWindow, and
    // this runs on the main thread, where AppKit objects may be used.
    let ns_window = unsafe { &*(pointer as *const NSWindow) };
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
        // Left click opens the popover; the menu is on right click. Linux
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
                toggle_popover(tray.app_handle(), rect);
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
