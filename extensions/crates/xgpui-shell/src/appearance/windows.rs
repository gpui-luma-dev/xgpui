use gpui::{App, Window, WindowAppearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    UI::ViewManagement::{UIColorType, UISettings},
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
    },
    core::BOOL,
};

pub fn read() -> Option<WindowAppearance> {
    // Match GPUI's foreground luminance test, bypassing the app override.
    let color = UISettings::new()
        .ok()?
        .GetColorValue(UIColorType::Foreground)
        .ok()?;
    Some(
        if 5 * u32::from(color.G) + 2 * u32::from(color.R) + u32::from(color.B) > 8 * 128 {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        },
    )
}

pub fn apply(window: &Window, value: Option<WindowAppearance>, cx: &App) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let dark: BOOL = matches!(
        value.unwrap_or_else(|| cx.window_appearance()),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
    .into();
    // SAFETY: GPUI owns the borrowed HWND. DWM copies this BOOL synchronously.
    // Older Windows releases may not support this attribute.
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as *mut _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
    }
}
