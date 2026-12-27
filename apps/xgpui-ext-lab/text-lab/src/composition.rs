//! Two text fields, to see that a click ends an unfinished composition (#621).
use super::input::TextInput;
use gpui::{prelude::*, *};

pub(super) struct CompositionLab {
    first: Entity<TextInput>,
    second: Entity<TextInput>,
}

impl CompositionLab {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = cx.new(|cx| TextInput::new("", cx).with_label("First field"));
        let second = cx.new(|cx| TextInput::new("", cx).with_label("Second field"));
        // Register both editors in the same tab order as the shell controls.
        let first_focus = first.focus_handle(cx).tab_stop(true);
        second.focus_handle(cx).tab_stop(true);
        window.focus(&first_focus, cx);
        Self { first, second }
    }
}

impl Render for CompositionLab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x111827))
            .text_color(rgb(0xeff4fc))
            .font_family("IBM Plex Sans")
            .child(div().text_size(px(24.)).child("Composition and focus"))
            .child("macOS: in the first field, press Option-E (U.S. layout), click the second field and type e. It should read e, not é.")
            .child("With a Japanese IME (macOS, Windows, Wayland or X11 XIM): type a phrase without committing it, click the second field and type a. The phrase should stay in the first field only. On Windows and Linux, check that the first field keeps the unfinished phrase exactly once and its underline clears.")
            .child("Use Tab and Shift+Tab to move between the fields and any client-side window controls.")
            .child("First field")
            .child(self.first.clone())
            .child("Second field")
            .child(self.second.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use xgpui_ext_lab::LabApp;

    #[gpui::test]
    fn tab_routes_editing_between_fields_and_shell_controls(cx: &mut TestAppContext) {
        cx.set_platform_info(PlatformInfo {
            os: OperatingSystem::Linux,
            target: PlatformTarget::Native,
        });
        let mut fields = None;
        let handle = cx.update(|app| {
            crate::input::bind_keys(app);
            xgpui_ext_lab::bind_focus_keys(app);
            app.open_lab_window(WindowOptions::default(), |window, app| {
                let view = app.new(|cx| CompositionLab::new(window, cx));
                let lab = view.read(app);
                fields = Some([lab.first.focus_handle(app), lab.second.focus_handle(app)]);
                view
            })
            .unwrap()
        });
        let [first, second] = fields.unwrap();
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.simulate_window_decorations_change(
            handle.into(),
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        visual.update(|window, app| {
            window.activate_window();
            window.draw(app).clear(app);
            assert!(first.is_focused(window));
        });
        visual.simulate_keystrokes("a b c left backspace tab");
        visual.update(|window, _| assert!(second.is_focused(window)));
        visual.simulate_keystrokes("x shift-tab ctrl-a ctrl-c");
        visual.update(|window, app| {
            assert!(first.is_focused(window));
            assert_eq!(
                app.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("ac")
            );
        });
        // Windows caption buttons are native and outside the GPUI tab order.
        #[cfg(not(target_os = "windows"))]
        {
            visual.simulate_keystrokes("shift-tab");
            visual.update(|window, app| {
                assert!(window.focused(app).is_some());
                assert!(!first.is_focused(window) && !second.is_focused(window));
            });
            visual.simulate_keystrokes("tab");
        }
        visual.simulate_keystrokes("tab ctrl-a ctrl-c");
        visual.update(|window, app| {
            assert!(second.is_focused(window));
            assert_eq!(
                app.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("x")
            );
        });
    }
}
