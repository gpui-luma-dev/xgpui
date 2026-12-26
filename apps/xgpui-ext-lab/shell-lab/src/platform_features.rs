//! Desktop preferences, the appearance override and file drag-out (#654).
//!
//! What to try (also printed in the window):
//! - Appearance: force Light or Dark and compare the native title bar with the
//!   system theme. With an override set, changing the system theme leaves the
//!   title bar alone; System follows it again.
//! - Preferences: change the accent color, animation effects, text size or a
//!   contrast theme in the system settings; the readings update in place.
//! - Drag-out: drag the file chip out of the window onto a folder. A copy of the
//!   file lands there. Drag it out and back in to check the drag survives.

use gpui::{prelude::*, *};
use std::path::PathBuf;

struct PlatformFeatures {
    file: PathBuf,
    requested: Option<WindowAppearance>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone)]
struct DraggedFile(PathBuf);

struct DragPreview;

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0x3584e4))
            .text_color(rgb(0xffffff))
            .child("xgpui-drag-out.txt")
    }
}

fn file_name_and_directory(path: &std::path::Path) -> (PathBuf, bool) {
    (path.to_path_buf(), path.is_dir())
}

impl PlatformFeatures {
    fn appearance_button(
        &self,
        label: &'static str,
        appearance: Option<WindowAppearance>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(label)
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(0x8a949e))
            .cursor_pointer()
            .when(self.requested == appearance, |button| {
                button.bg(rgb(0x3584e4)).text_color(rgb(0xffffff))
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.requested = appearance;
                cx.set_window_appearance(appearance);
                cx.notify();
            }))
    }
}

impl Render for PlatformFeatures {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let preferences = cx.desktop_preferences();
        let accent = preferences.accent_color;
        let file = self.file.clone();
        div()
            .size_full()
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(if dark { 0x1f2328 } else { 0xf6f8fa }))
            .text_color(rgb(if dark { 0xe6edf3 } else { 0x17212b }))
            .child("Appearance override (title bar and border)")
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.appearance_button("System", None, cx))
                    .child(self.appearance_button("Light", Some(WindowAppearance::Light), cx))
                    .child(self.appearance_button("Dark", Some(WindowAppearance::Dark), cx)),
            )
            .child(format!("Window appearance: {:?}", window.appearance()))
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
            .child("File drag-out (drag onto a folder to copy)")
            .child(
                div()
                    .id("drag-file")
                    .w_64()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0x8a949e))
                    .cursor_grab()
                    .child("xgpui-drag-out.txt")
                    .on_drag(DraggedFile(file), |_, _, _, cx| cx.new(|_| DragPreview))
                    .external_drag_payload(|file: &DraggedFile, _, _| {
                        Some(ExternalDragPayload::Files(FileDragPaths::new([
                            file_name_and_directory(&file.0),
                        ])))
                    }),
            )
    }
}

pub(super) fn open(cx: &mut App) -> anyhow::Result<()> {
    let file = std::env::temp_dir().join("xgpui-drag-out.txt");
    std::fs::write(&file, "Dragged out of the xgpui shell lab.\n")?;
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(520.), px(520.)), cx)),
            titlebar: Some(TitlebarOptions {
                title: Some("Platform features".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| PlatformFeatures {
                file,
                requested: None,
                _subscriptions: [
                    cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
                    cx.observe_desktop_preferences({
                        let view = cx.weak_entity();
                        move |cx| {
                            view.update(cx, |_, cx| cx.notify()).ok();
                        }
                    }),
                ],
            })
        },
    )?;
    Ok(())
}
