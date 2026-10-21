#![cfg(target_os = "windows")]

mod clipboard;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
mod directx_atlas;
mod directx_devices;
mod directx_renderer;
mod dispatcher;
mod display;
mod events;
mod keyboard;
mod platform;
mod system_notifications;
mod system_settings;
mod util;
mod vsync;
mod window;
mod wrapper;

pub(crate) use clipboard::*;
pub(crate) use destination_list::*;
pub(crate) use direct_write::*;
pub(crate) use directx_atlas::*;
pub(crate) use directx_devices::*;
pub(crate) use directx_renderer::*;
pub(crate) use dispatcher::*;
pub(crate) use display::*;
pub(crate) use events::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
pub(crate) use system_notifications::*;
pub(crate) use system_settings::*;
pub(crate) use util::*;
pub(crate) use vsync::*;
pub(crate) use window::*;
pub(crate) use wrapper::*;

pub use platform::WindowsPlatform;

pub(crate) use windows::Win32::Foundation::HWND;

/// Apex patch: an app-wide zoom on top of Windows' display scale, so the whole UI (text, controls, hit testing,
/// window sizes) scales as it would at a higher DPI. 1.0 is none.
pub mod zoom {
    use std::sync::atomic::{AtomicU32, Ordering};

    static ZOOM: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0f32

    /// The zoom now.
    pub fn get() -> f32 {
        f32::from_bits(ZOOM.load(Ordering::Relaxed))
    }

    /// Sets the zoom (clamped to 0.5–3.0). Windows made after this use it; call [`apply`] for the ones already open.
    pub fn set(zoom: f32) {
        let zoom = if zoom.is_finite() { zoom.clamp(0.5, 3.0) } else { 1.0 };
        ZOOM.store(zoom.to_bits(), Ordering::Relaxed);
    }

    /// Tells the window `hwnd` (a raw `HWND`) to take the zoom now.
    pub fn apply(hwnd: isize) {
        use windows::Win32::{
            Foundation::{HWND, LPARAM, WPARAM},
            UI::WindowsAndMessaging::PostMessageW,
        };
        unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), crate::events::WM_GPUI_ZOOM_CHANGED, WPARAM(0), LPARAM(0)) }.ok();
    }

    /// The scale for a display at `dpi`, with the zoom.
    pub(crate) fn scale_for_dpi(dpi: f32) -> f32 {
        dpi / windows::Win32::UI::WindowsAndMessaging::USER_DEFAULT_SCREEN_DPI as f32 * get()
    }
}
