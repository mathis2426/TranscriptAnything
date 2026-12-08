//! Floating preview window shown during a dictation (doc 06, §2.5).
//!
//! Declared in `tauri.conf.json` (label `overlay`, URL `index.html#/overlay`):
//! small, borderless, always on top, hidden by default and **not focusable**,
//! so that showing it never takes the focus away from the application the
//! user is dictating into. The text arrives through the `dictation://preview`
//! event, emitted to this window only.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, Runtime, WebviewWindow};

pub const OVERLAY_LABEL: &str = "overlay";
pub const PREVIEW_EVENT: &str = "dictation://preview";

/// Distance from the bottom of the work area, in logical pixels.
const BOTTOM_MARGIN: f64 = 96.0;

#[derive(Debug, Clone, Serialize)]
pub struct PreviewPayload {
    pub text: String,
}

fn overlay<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<WebviewWindow<R>> {
    app.get_webview_window(OVERLAY_LABEL)
        .ok_or_else(|| tauri::Error::WindowNotFound)
}

/// Shows `text` in the preview window, or hides the window when `text` is
/// `None`.
pub fn preview<R: Runtime>(app: &AppHandle<R>, text: Option<String>) -> tauri::Result<()> {
    let window = overlay(app)?;
    match text {
        Some(text) => {
            place(app, &window)?;
            show_without_focus(&window)?;
            app.emit_to(OVERLAY_LABEL, PREVIEW_EVENT, PreviewPayload { text })
        }
        None => hide(&window),
    }
}

/// Bottom-centre of the monitor under the mouse cursor.
fn place<R: Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>) -> tauri::Result<()> {
    let monitor = match app.cursor_position() {
        Ok(p) => app.monitor_from_point(p.x, p.y)?,
        Err(_) => None,
    };
    let Some(monitor) = monitor.or(app.primary_monitor()?) else {
        return Ok(());
    };
    let area = monitor.work_area();
    let size = window.outer_size()?;
    let margin = (BOTTOM_MARGIN * monitor.scale_factor()) as i32;
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = area.position.y + area.size.height as i32 - size.height as i32 - margin;
    window.set_position(PhysicalPosition::new(x, y))
}

/// On Windows, `WebviewWindow::show` calls `ShowWindow(SW_SHOW)`, which
/// activates the window. `SW_SHOWNOACTIVATE` keeps the focus where it is (the
/// window is also created with `WS_EX_NOACTIVATE` through `focusable: false`).
#[cfg(windows)]
fn show_without_focus<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    let window = window.clone();
    window.clone().run_on_main_thread(move || {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
            ShowWindow,
        };
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: `hwnd` is the live handle of our own window, used on
            // the thread that owns it.
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    })
}

/// Hides with the same API as [`show_without_focus`]: Tauri's own visibility
/// flag was not updated by `ShowWindow`, so `WebviewWindow::hide` would think
/// the window is already hidden.
#[cfg(windows)]
fn hide<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    let window = window.clone();
    window.clone().run_on_main_thread(move || {
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: see `show_without_focus`.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    })
}

#[cfg(not(windows))]
fn show_without_focus<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    window.show()
}

#[cfg(not(windows))]
fn hide<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    window.hide()
}
