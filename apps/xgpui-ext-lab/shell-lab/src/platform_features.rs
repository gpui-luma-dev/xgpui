//! Compare independent window chrome against live desktop and application preferences.
use gpui::{prelude::*, *};
use xgpui_shell::{ShellApp, ShellOptions, ShellWindowAppearance, SystemAppearance};

#[derive(Default)]
struct AppChoice(Option<WindowAppearance>);
impl Global for AppChoice {}

struct PlatformFeatures {
    events: usize,
    _subscriptions: [Subscription; 4],
}

impl PlatformFeatures {
    fn choices(
        &self,
        application: bool,
        selected: Option<WindowAppearance>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = if application {
            "Application"
        } else {
            "This window"
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w(px(120.)).child(label))
            .children(
                [
                    (if application { "System" } else { "Follow app" }, None),
                    ("Light", Some(WindowAppearance::Light)),
                    ("Dark", Some(WindowAppearance::Dark)),
                ]
                .into_iter()
                .map(|(name, choice)| {
                    div()
                        .id(SharedString::from(format!("{label}-{name}")))
                        .debug_selector(move || format!("{label}-{name}"))
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(0x8a949e))
                        .cursor_pointer()
                        .when(selected == choice, |button| {
                            button.bg(rgb(0x3584e4)).text_color(rgb(0xffffff))
                        })
                        .child(name)
                        .on_click(cx.listener(move |_, _, window, cx| {
                            if application {
                                cx.set_window_appearance(choice);
                                cx.set_global(AppChoice(choice));
                            } else {
                                window.set_shell_appearance(choice, cx);
                            }
                            cx.notify();
                        }))
                }),
            )
    }
}

impl Render for PlatformFeatures {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let effective = window.shell_appearance(cx);
        let dark = matches!(
            effective,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let selected = cx.global::<AppChoice>().0;
        let preferences = cx.desktop_preferences();
        let accent = preferences.accent_color;
        div()
            .size_full()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(if dark { 0x1f2328 } else { 0xf6f8fa }))
            .text_color(rgb(if dark { 0xe6edf3 } else { 0x17212b }))
            .child("Pin opposite appearances in two windows, then change the host theme.")
            .child(
                div()
                    .id("another-window")
                    .debug_selector(|| "another-window".into())
                    .cursor_pointer()
                    .underline()
                    .child("Open another window")
                    .on_click(|_, _, cx| {
                        if let Err(error) = open(cx) {
                            eprintln!("{error}");
                        }
                    }),
            )
            .child(self.choices(true, selected, cx))
            .child(self.choices(false, window.shell_appearance_override(cx), cx))
            .child(format!(
                "System: {:?}   •   Host changes: {}",
                cx.system_appearance(),
                self.events
            ))
            .child(format!(
                "Application: {:?}   •   Shell: {effective:?}   •   GPUI window: {:?}",
                cx.window_appearance(),
                window.appearance()
            ))
            .child("Desktop preferences (change them in system settings)")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(format!("Accent color: {accent:?}"))
                    .when_some(accent, |row, [r, g, b]| {
                        let channel = |value: f32| (value * 255.).round() as u32;
                        row.child(
                            div()
                                .size_4()
                                .rounded_sm()
                                .bg(rgb(channel(r) << 16 | channel(g) << 8 | channel(b))),
                        )
                    }),
            )
            .child(format!("High contrast: {:?}", preferences.high_contrast))
            .child(format!("Reduced motion: {:?}", preferences.reduced_motion))
            .child(format!("Text scale: {:?}", preferences.text_scale))
    }
}

pub(super) fn open(cx: &mut App) -> anyhow::Result<()> {
    if !cx.has_global::<AppChoice>() {
        cx.set_global(AppChoice::default());
    }
    // Leave the other window visible when comparing opposite choices.
    let dimensions = size(px(640.), px(590.));
    let mut bounds = Bounds::centered(None, dimensions, cx);
    if let Some(display) = cx.primary_display() {
        let area = display.visible_bounds();
        let offset = ((area.size.width - dimensions.width) / 2.).clamp(px(0.), px(328.));
        bounds.origin.x += if cx.windows().len().is_multiple_of(2) {
            -offset
        } else {
            offset
        };
    }
    cx.open_shell_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_decorations: (cx.platform_info().os == OperatingSystem::Linux)
                .then_some(WindowDecorations::Client),
            titlebar: Some(TitlebarOptions {
                title: Some("Platform features".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        ShellOptions::default(),
        move |window, cx| {
            cx.new(|cx: &mut Context<PlatformFeatures>| {
                let view = cx.weak_entity();
                PlatformFeatures {
                    events: 0,
                    _subscriptions: [
                        cx.observe_global::<AppChoice>(|_, cx| cx.notify()),
                        cx.observe_system_appearance(move |cx| {
                            view.update(cx, |view, cx| {
                                view.events += 1;
                                cx.notify();
                            })
                            .ok();
                        }),
                        cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
                        cx.observe_desktop_preferences({
                            let view = cx.weak_entity();
                            move |cx| {
                                view.update(cx, |_, cx| cx.notify()).ok();
                            }
                        }),
                    ],
                }
            })
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AppChoice, ShellWindowAppearance, open};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowAppearance};

    #[gpui::test]
    fn platform_controls_target_the_selected_window(cx: &mut TestAppContext) {
        fn click(view: &mut VisualTestContext, selector: &'static str) {
            view.run_until_parked();
            let bounds = view.debug_bounds(selector).expect(selector);
            view.simulate_click(bounds.center(), Modifiers::default());
            view.run_until_parked();
        }
        let first = cx.update(|app| {
            open(app).unwrap();
            app.windows()[0]
        });
        let mut one = VisualTestContext::from_window(first, cx);
        click(&mut one, "This window-Dark");
        click(&mut one, "another-window");
        let second = cx.update(|app| {
            app.windows()
                .into_iter()
                .find(|w| w.window_id() != first.window_id())
                .unwrap()
        });
        let mut two = VisualTestContext::from_window(second, cx);
        click(&mut two, "This window-Light");
        click(&mut two, "Application-Dark");
        one.update(|window, app| {
            assert_eq!(app.global::<AppChoice>().0, Some(WindowAppearance::Dark));
            assert_eq!(window.shell_appearance(app), WindowAppearance::Dark);
        });
        click(&mut one, "This window-Follow app");
        one.update(|window, app| assert_eq!(window.shell_appearance_override(app), None));
        two.update(|window, app| {
            assert_eq!(
                window.shell_appearance_override(app),
                Some(WindowAppearance::Light)
            )
        });
    }
}
