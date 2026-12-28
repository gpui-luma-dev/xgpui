use gpui::{App, Window, WindowAppearance};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAppearanceNameVibrantDark, NSAppearanceNameVibrantLight, NSView,
};
use objc2_foundation::{NSUserDefaults, ns_string};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn read() -> Option<WindowAppearance> {
    // AppKit's effectiveAppearance includes NSApplication's explicit choice.
    let style =
        NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleInterfaceStyle"));
    Some(if style.as_deref() == Some(ns_string!("Dark")) {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    })
}

pub fn apply(window: &Window, value: Option<WindowAppearance>, _: &App) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI lends a live NSView on the main thread for this call.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    if let Some(native) = view.window() {
        let appearance = value.and_then(|value| {
            // SAFETY: These AppKit constants are available on supported macOS versions.
            let name = unsafe {
                match value {
                    WindowAppearance::Light => NSAppearanceNameAqua,
                    WindowAppearance::Dark => NSAppearanceNameDarkAqua,
                    WindowAppearance::VibrantLight => NSAppearanceNameVibrantLight,
                    WindowAppearance::VibrantDark => NSAppearanceNameVibrantDark,
                }
            };
            NSAppearance::appearanceNamed(name)
        });
        native.setAppearance(appearance.as_deref());
    }
}
