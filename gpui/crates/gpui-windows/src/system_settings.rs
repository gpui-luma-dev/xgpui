use std::{
    cell::Cell,
    ffi::{c_uint, c_void},
};

use crate::WM_GPUI_DESKTOP_PREFERENCES_CHANGED;
use gpui::DesktopPreferences;
use gpui_util::ResultExt;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::{
    Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
    WindowsAndMessaging::{
        PostMessageW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SPI_GETWHEELSCROLLCHARS,
        SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_ACTION,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    },
};

/// The preferences Windows reports. Windows has no desktop font description or
/// title-bar click actions, so those stay unset.
pub(crate) fn system_desktop_preferences() -> DesktopPreferences {
    let ui_settings = UISettings::new().log_err();
    DesktopPreferences {
        accent_color: ui_settings.as_ref().and_then(|settings| {
            let color = settings.GetColorValue(UIColorType::Accent).log_err()?;
            Some([color.R, color.G, color.B].map(|channel| f32::from(channel) / 255.))
        }),
        high_contrast: system_high_contrast(),
        reduced_motion: system_reduced_motion(),
        text_scale: ui_settings
            .as_ref()
            .and_then(|settings| settings.TextScaleFactor().log_err())
            .map(|scale| scale as f32),
        ..Default::default()
    }
}

fn system_reduced_motion() -> Option<bool> {
    let mut animations = windows::core::BOOL::default();
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes a BOOL to this buffer.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut animations).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    }
    .log_err()?;
    Some(!animations.as_bool())
}

/// Posts a preference change to the platform window when the text size setting
/// changes, which arrives as a WinRT event rather than a window message.
pub(crate) struct TextScaleWatcher {
    ui_settings: UISettings,
    token: i64,
}

impl TextScaleWatcher {
    pub(crate) fn new(window: HWND, validation_number: usize) -> windows::core::Result<Self> {
        let ui_settings = UISettings::new()?;
        // The handler runs on a thread pool thread, and `HWND` isn't `Send`.
        let window = window.0 as isize;
        let token = ui_settings.TextScaleFactorChanged(&TypedEventHandler::new(move |_, _| {
            // SAFETY: Posting to a destroyed window only returns an error.
            unsafe {
                PostMessageW(
                    Some(HWND(window as *mut c_void)),
                    WM_GPUI_DESKTOP_PREFERENCES_CHANGED,
                    WPARAM(validation_number),
                    LPARAM(0),
                )
            }
            .log_err();
            Ok(())
        }))?;
        Ok(Self { ui_settings, token })
    }
}

impl Drop for TextScaleWatcher {
    fn drop(&mut self) {
        self.ui_settings
            .RemoveTextScaleFactorChanged(self.token)
            .log_err();
    }
}

pub(crate) fn system_high_contrast() -> Option<bool> {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: SPI_GETHIGHCONTRAST writes a HIGHCONTRASTW to this initialized buffer.
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    }
    .log_err()?;
    Some(contrast.dwFlags.contains(HCF_HIGHCONTRASTON))
}

/// Windows settings pulled from SystemParametersInfo
/// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow
#[derive(Default, Debug, Clone)]
pub(crate) struct WindowsSystemSettings {
    pub(crate) mouse_wheel_settings: MouseWheelSettings,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct MouseWheelSettings {
    /// SEE: SPI_GETWHEELSCROLLCHARS
    pub(crate) wheel_scroll_chars: Cell<u32>,
    /// SEE: SPI_GETWHEELSCROLLLINES
    pub(crate) wheel_scroll_lines: Cell<u32>,
}

impl WindowsSystemSettings {
    pub(crate) fn new() -> Self {
        let mut settings = Self::default();
        settings.init();
        settings
    }

    fn init(&mut self) {
        self.mouse_wheel_settings.update();
    }

    pub(crate) fn update(&self, wparam: usize) {
        match SYSTEM_PARAMETERS_INFO_ACTION(wparam as u32) {
            SPI_GETWHEELSCROLLLINES | SPI_GETWHEELSCROLLCHARS => self.update_mouse_wheel_settings(),
            _ => {}
        }
    }

    fn update_mouse_wheel_settings(&self) {
        self.mouse_wheel_settings.update();
    }
}

impl MouseWheelSettings {
    fn update(&self) {
        self.update_wheel_scroll_chars();
        self.update_wheel_scroll_lines();
    }

    fn update_wheel_scroll_chars(&self) {
        let mut value = c_uint::default();
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLCHARS,
                0,
                Some((&mut value) as *mut c_uint as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )
        };

        if result.log_err() != None && self.wheel_scroll_chars.get() != value {
            self.wheel_scroll_chars.set(value);
        }
    }

    fn update_wheel_scroll_lines(&self) {
        let mut value = c_uint::default();
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some((&mut value) as *mut c_uint as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )
        };

        if result.log_err() != None && self.wheel_scroll_lines.get() != value {
            self.wheel_scroll_lines.set(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_every_preference_windows_has() {
        let preferences = system_desktop_preferences();
        assert!(preferences.high_contrast.is_some());
        assert!(preferences.reduced_motion.is_some());
        let accent = preferences.accent_color.expect("accent color");
        assert!(accent.iter().all(|channel| (0.0..=1.0).contains(channel)));
        assert!(preferences.text_scale.expect("text scale") >= 1.);
    }
}
