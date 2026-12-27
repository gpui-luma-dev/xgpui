//! Real display-server smoke check. Run explicitly under Wayland or X11.
#[cfg(target_os = "linux")]
fn main() {
    use gpui::{prelude::*, *};
    use gpui_linux::system_cursor::{
        LinuxCursorAccess, LinuxCursorAvailability, LinuxCursorBackend, LinuxSystemCursor,
    };
    use std::{cell::Cell, rc::Rc};
    use xgpui_ext_lab::{LabApp, LabWindowTitle};

    struct Probe {
        frames: usize,
        closing: bool,
        completed: Rc<Cell<usize>>,
        title: &'static str,
    }
    impl Render for Probe {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.frames += 1;
            eprintln!("Linux smoke window frame {}", self.frames);
            if self.frames == 1 {
                window.on_next_frame(|window, cx| window.request_close(cx));
                // Ask the compositor to activate this window. On Wayland this runs an
                // xdg_activation token round trip that wayland-protocol-check.sh verifies.
                window.activate_window();
                window.request_attention();
            }
            // Both platform delivery and the GPUI observer run asynchronously.
            // Some compositors can finish three frames before dispatching them.
            assert!(self.frames < 300, "appearance change was not delivered");
            if !self.closing && self.frames >= 3 && window.appearance() == WindowAppearance::Light {
                self.closing = true;
                let completed = self.completed.clone();
                let expected_title = format!("{} (updated)", self.title);
                window.on_next_frame(move |window, cx| {
                    assert_eq!(window.appearance(), WindowAppearance::Light);
                    assert!(window.viewport_size().width > px(0.));
                    assert!(window.viewport_size().height > px(0.));
                    assert_eq!(window.lab_title(), expected_title);
                    assert!(
                        !window.painted_quads().is_empty(),
                        "window must paint content"
                    );
                    match window.window_decorations() {
                        Decorations::Client { tiling } => {
                            assert!(
                                window.client_inset().is_some_and(|inset| inset > px(0.)),
                                "client-decorated window must have the shared resize frame"
                            );
                            if !tiling.is_tiled()
                                && let WindowBounds::Windowed(outer) = window.window_bounds()
                                && let WindowBounds::Windowed(inner) = window.inner_window_bounds()
                            {
                                assert!(inner.size.width < outer.size.width);
                                assert!(inner.size.height < outer.size.height);
                            }
                            if cx.compositor_name() == "X11" {
                                window.request_decorations(WindowDecorations::Server);
                                assert_eq!(window.window_decorations(), Decorations::Server);
                                assert_eq!(
                                    window.inner_window_bounds(),
                                    window.window_bounds(),
                                    "server decoration requests must clear client insets immediately"
                                );
                            }
                        }
                        // Wayland retains the client inset for a future client
                        // configure. It must not shrink a server-decorated window.
                        Decorations::Server => assert_eq!(
                            window.inner_window_bounds(),
                            window.window_bounds(),
                            "server decorations must not reserve client frame space"
                        ),
                    }
                    let count = completed.get() + 1;
                    completed.set(count);
                    window.request_close(cx);
                    if count == 2 {
                        cx.quit();
                    }
                });
            } else if !self.closing {
                // Repaint the shell as well as the content, independent of element caching.
                window.on_next_frame(|window, _| window.refresh());
            }
            div()
                .size_full()
                .bg(rgb(0x224466))
                .text_color(white())
                .child("Linux lab CI content")
        }
    }
    let completed = Rc::new(Cell::new(0));
    let done = completed.clone();
    let closed = Rc::new(Cell::new(0));
    let closed_windows = closed.clone();
    let (platform, cursor_access) = LinuxCursorAccess::create_platform(WindowingModes::all());
    Application::with_platform(platform).run(move |cx| {
        assert!(
            !cx.displays().is_empty(),
            "smoke test needs a real display server"
        );
        cx.on_window_closed(move |_, _| closed_windows.set(closed_windows.get() + 1))
            .detach();
        let wayland = matches!(
            cursor_access.backend(),
            LinuxCursorBackend::WaylandShape | LinuxCursorBackend::WaylandTheme
        );
        cx.set_window_appearance(Some(WindowAppearance::Dark));
        assert_eq!(cx.window_appearance(), WindowAppearance::Dark);
        for (decorations, title) in [
            (None, "Linux default window"),
            (Some(WindowDecorations::Client), "Linux client window"),
        ] {
            let completed = completed.clone();
            let cursor_access = cursor_access.clone();
            cx.open_lab_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(20.), px(20.)),
                        size(px(480.), px(320.)),
                    ))),
                    window_decorations: decorations,
                    // Wayland activation tokens carry the app id; without one the
                    // backend doesn't request a token (as for real apps, which set it).
                    app_id: Some("dev.xgpui.linux-smoke".into()),
                    ..Default::default()
                },
                move |window, cx| {
                    // Exercise Wayland close both with and without a native override.
                    let cursor = LinuxSystemCursor::Default;
                    if wayland
                        && decorations.is_none()
                        && cursor_access.availability(window, cursor)
                            != LinuxCursorAvailability::Unavailable
                    {
                        cursor_access
                            .set_for_window(window, Some(cursor))
                            .expect("set a native cursor before closing the Wayland window");
                    }
                    assert_eq!(window.appearance(), WindowAppearance::Dark);
                    let veto_next = Cell::new(true);
                    window.on_window_should_close(cx, move |window, _| {
                        if veto_next.replace(false) {
                            // Seeing this title on a later frame proves the callback
                            // ran and the veto kept this particular window alive.
                            window.set_lab_title(&format!("{title} (updated)"));
                            return false;
                        }
                        true
                    });
                    window.set_lab_title(title);
                    let notice = xgpui_ext_lab::negotiate_wide(window);
                    let status = window.color_status();
                    assert!(
                        status.effective() == WindowColorMode::WideGamutSdr || notice.is_some(),
                        "fallback must provide a user notice"
                    );
                    cx.new(|_| Probe {
                        frames: 0,
                        closing: false,
                        completed,
                        title,
                    })
                },
            )
            .expect("open real Linux lab window");
        }
        cx.set_window_appearance(Some(WindowAppearance::Light));
        assert_eq!(cx.window_appearance(), WindowAppearance::Light);
        cx.activate(true);
    });
    assert_eq!(
        done.get(),
        2,
        "both default and client-decorated windows must complete frames"
    );
    assert_eq!(closed.get(), 2, "both windows must close cleanly");
    println!(
        "Linux display smoke passed: window creation, rendered frames, titles, decoration geometry, close vetoes and color negotiation"
    );
}

#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("linux_windows requires a Linux display server");
}
