//! Optional desktop preferences for toolkit-owned window frames.

/// Desktop preferences exposed by the platform, independent of a particular toolkit.
///
/// `None` means unavailable or unset, not an instruction to override an app's defaults.
/// Linux reads Settings portal keys with optional native desktop fallbacks.
/// Windows reports the accent color, high contrast, reduced motion and the text size
/// setting. Color scheme and button placement retain their existing separate APIs.
/// These preferences do not change application styling or behavior automatically.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopPreferences {
    /// Preferred accent as encoded sRGB components in the inclusive range 0–1.
    pub accent_color: Option<[f32; 3]>,
    /// Whether the desktop explicitly requests high contrast.
    pub high_contrast: Option<bool>,
    /// Whether the desktop explicitly requests reduced motion.
    pub reduced_motion: Option<bool>,
    /// Positive logical text scale, independent of device/display scaling. Linux reports
    /// GNOME's `text-scaling-factor` clamped to 0.5–3.0; see [`crate::App::text_scale_factor`].
    pub text_scale: Option<f32>,
    /// Desktop font description, for example `Cantarell 11`; not a font family alone.
    pub font: Option<String>,
    /// Preferred title-bar double-click action, when exposed by the desktop.
    pub titlebar_double_click: Option<TitlebarAction>,
    /// Preferred title-bar middle-click action, when exposed by the desktop.
    pub titlebar_middle_click: Option<TitlebarAction>,
    /// Preferred title-bar right-click action, when exposed by the desktop.
    pub titlebar_right_click: Option<TitlebarAction>,
}

/// The smallest text scale factor a desktop preference can set.
const MIN_TEXT_SCALE_FACTOR: f32 = 0.5;
/// The largest text scale factor a desktop preference can set.
const MAX_TEXT_SCALE_FACTOR: f32 = 3.;

/// The text scale factor for a desktop text scale: clamped to a usable range, or `1.0` when
/// unset or not a positive number.
pub(crate) fn clamped_text_scale_factor(text_scale: Option<f32>) -> f32 {
    text_scale
        .filter(|scale| scale.is_finite() && *scale > 0.)
        .map_or(1., |scale| {
            scale.clamp(MIN_TEXT_SCALE_FACTOR, MAX_TEXT_SCALE_FACTOR)
        })
}

/// A supported desktop title-bar action. Unsupported actions remain unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarAction {
    /// Intentionally take no action.
    None,
    /// Toggle maximization when the window supports it.
    ToggleMaximize,
    /// Minimize when the window supports it.
    Minimize,
    /// Display the platform window menu when supported.
    Menu,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    fn observers_read_the_new_snapshot_and_stop_when_dropped(cx: &mut crate::TestAppContext) {
        let received = Rc::new(RefCell::new(Vec::new()));
        let observations = received.clone();
        let subscription = cx.update(|app| {
            assert_eq!(app.desktop_preferences(), DesktopPreferences::default());
            app.observe_desktop_preferences(move |app| {
                observations.borrow_mut().push(app.desktop_preferences());
            })
        });
        let preferences = DesktopPreferences {
            high_contrast: Some(true),
            reduced_motion: Some(false),
            text_scale: Some(1.5),
            ..Default::default()
        };
        cx.test_platform()
            .simulate_desktop_preferences(preferences.clone());
        assert_eq!(*received.borrow(), vec![preferences]);
        drop(subscription);
        cx.test_platform()
            .simulate_desktop_preferences(DesktopPreferences::default());
        assert_eq!(received.borrow().len(), 1);
        cx.update(|app| assert_eq!(app.desktop_preferences(), DesktopPreferences::default()));
    }

    #[test]
    fn text_scale_factor_is_clamped_to_a_usable_range() {
        assert_eq!(clamped_text_scale_factor(None), 1.0);
        assert_eq!(clamped_text_scale_factor(Some(1.25)), 1.25);
        assert_eq!(clamped_text_scale_factor(Some(0.1)), 0.5, "clamped up");
        assert_eq!(clamped_text_scale_factor(Some(10.0)), 3.0, "clamped down");
        assert_eq!(clamped_text_scale_factor(Some(f32::INFINITY)), 1.0);
        for invalid in [0.0, -1.0, f32::NAN, f32::NEG_INFINITY] {
            assert_eq!(clamped_text_scale_factor(Some(invalid)), 1.0, "{invalid}");
        }
    }

    /// #583, decision D6: the text scale factor derives from the desktop preferences, and one
    /// change notifies each kind of observer once, desktop preferences first.
    #[gpui::test]
    fn one_text_scale_change_notifies_both_observers_once(cx: &mut crate::TestAppContext) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let _subscriptions = cx.update(|app| {
            assert_eq!(app.text_scale_factor(), 1.0);
            let desktop = events.clone();
            let text = events.clone();
            [
                app.observe_desktop_preferences(move |app| {
                    desktop
                        .borrow_mut()
                        .push(("desktop", app.desktop_preferences().text_scale));
                }),
                app.on_text_scale_factor_change(move |app| {
                    text.borrow_mut()
                        .push(("text scale", Some(app.text_scale_factor())));
                }),
            ]
        });
        let set = |text_scale: Option<f32>, high_contrast: Option<bool>| {
            cx.test_platform()
                .simulate_desktop_preferences(DesktopPreferences {
                    text_scale,
                    high_contrast,
                    ..Default::default()
                });
            events.take()
        };

        assert_eq!(
            set(Some(1.5), None),
            [("desktop", Some(1.5)), ("text scale", Some(1.5))]
        );
        // Another preference changed; the factor didn't.
        assert_eq!(set(Some(1.5), Some(true)), [("desktop", Some(1.5))]);
        assert_eq!(
            set(Some(10.0), Some(true)),
            [("desktop", Some(10.0)), ("text scale", Some(3.0))]
        );
        // Still 3.0 after clamping.
        assert_eq!(set(Some(20.0), Some(true)), [("desktop", Some(20.0))]);
        assert_eq!(
            set(None, Some(true)),
            [("desktop", None), ("text scale", Some(1.0))]
        );
        assert_eq!(set(Some(f32::NAN), Some(true)).len(), 1, "NaN reads as 1.0");
        cx.update(|app| assert_eq!(app.text_scale_factor(), 1.0));
    }
}
