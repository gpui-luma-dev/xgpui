//! Native window close with an instanced shader and blurred text shadow (#277, #445, #490).
//!
//! Windows destroys the HWND before GPUI drops its window, so anything that still
//! called Win32 with that handle afterwards logged `Invalid window handle`
//! (0x80070578, or `DRAGDROP_E_INVALIDHWND` from `RevokeDragDrop`). This closes one
//! window through each path, with a shader window keeping the app alive:
//! the system menu's Close (`SC_CLOSE`, sent by the caption X and Alt+F4), a plain
//! `WM_CLOSE`, and GPUI's `remove_window()`. The last window paints a text shadow
//! before closing, and the application must return normally without logging errors.
#[cfg(target_os = "windows")]
fn main() {
    use gpui::{prelude::*, *};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{cell::Cell, rc::Rc, sync::Mutex, time::Duration};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{IsWindow, PostMessageW, SC_CLOSE, WM_CLOSE, WM_SYSCOMMAND},
    };
    use xgpui_shader::{
        Brush, painted,
        typography::{SelectableText, TextShadow},
    };

    /// Records every warning and error the backend logs.
    struct Capture(Mutex<Vec<String>>);
    impl log::Log for Capture {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Warn
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                let line = format!("{} {}: {}", record.level(), record.target(), record.args());
                eprintln!("{line}");
                if record.level() == log::Level::Error {
                    self.0.lock().unwrap().push(line);
                }
            }
        }
        fn flush(&self) {}
    }
    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));
    log::set_logger(&CAPTURE).expect("install the capturing logger");
    log::set_max_level(log::LevelFilter::Warn);

    enum Surface {
        Plain,
        Shader(Brush),
        Shadow(Entity<SelectableText>),
    }
    impl Render for Surface {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            match self {
                Self::Shader(brush) => painted()
                    .size_full()
                    .bg_brush(brush.clone())
                    .into_any_element(),
                Self::Plain => div().size_full().bg(rgb(0x202020)).into_any_element(),
                Self::Shadow(text) => div()
                    .size_full()
                    .bg(black())
                    .text_color(rgb(0x0000ff))
                    .text_size(px(28.))
                    .child(text.clone())
                    .into_any_element(),
            }
        }
    }

    fn hwnd(window: &Window) -> HWND {
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
            .expect("window handle")
            .as_raw()
        else {
            panic!("not a Win32 window");
        };
        HWND(handle.hwnd.get() as *mut _)
    }

    let posted_last_close = Rc::new(Cell::new(false));
    let posted = posted_last_close.clone();
    gpui_platform::application().run(move |cx| {
        let open = |cx: &mut App, x: f32, surface: Surface| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(x), px(80.)),
                        size(px(200.), px(140.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| surface),
            )
            .expect("open real window")
        };
        let anchor = open(
            cx,
            40.,
            Surface::Shader(Brush::solid([0., 1., 0., 1.]).unwrap()),
        );
        let system_close = open(cx, 260., Surface::Plain);
        let plain_close = open(cx, 480., Surface::Plain);
        let removed = open(cx, 700., Surface::Plain);
        cx.activate(true);

        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let pause = |ms| executor.timer(Duration::from_millis(ms));
            pause(800).await;
            let system_hwnd = system_close
                .update(cx, |_, window, _| hwnd(window))
                .expect("system-close window");
            let plain_hwnd = plain_close
                .update(cx, |_, window, _| hwnd(window))
                .expect("plain-close window");
            let removed_hwnd = removed
                .update(cx, |_, window, _| hwnd(window))
                .expect("removed window");

            // 1. The caption X and Alt+F4 both arrive as SC_CLOSE.
            unsafe {
                PostMessageW(
                    Some(system_hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(SC_CLOSE as usize),
                    LPARAM(0),
                )
            }
            .expect("post SC_CLOSE");
            pause(500).await;
            // 2. A plain WM_CLOSE, as other apps and the taskbar send.
            unsafe { PostMessageW(Some(plain_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                .expect("post WM_CLOSE");
            pause(500).await;
            // 3. GPUI closing the window itself.
            removed
                .update(cx, |_, window, _| window.remove_window())
                .expect("remove window");
            // Give deferred drops, drag-drop revocation and cursor broadcasts time to run.
            pause(1500).await;

            let still_open: Vec<_> = [
                ("SC_CLOSE", system_hwnd),
                ("WM_CLOSE", plain_hwnd),
                ("remove_window", removed_hwnd),
            ]
            .into_iter()
            .filter(|(_, h)| unsafe { IsWindow(Some(*h)) }.as_bool())
            .map(|(path, _)| path)
            .collect();
            assert!(still_open.is_empty(), "windows still open: {still_open:?}");
            // #445: exercise an instanced brush in the last window.
            anchor
                .update(cx, |view, window, cx| {
                    let image = window.render_to_image().expect("read back shader frame");
                    let pixel = image.get_pixel(image.width() / 2, image.height() / 2).0;
                    assert!(
                        pixel[1] > 200 && pixel[0] < 50,
                        "missing green shader: {pixel:?}"
                    );
                    // #490: paint a blurred red glow around blue glyphs before closing.
                    *view = Surface::Shadow(cx.new(|cx| {
                        let mut text = SelectableText::new("Shadow", cx).unwrap();
                        text.set_shadow(
                            Some(TextShadow::glow(rgb(0xff0000).into(), px(8.)).unwrap()),
                            cx,
                        );
                        text
                    }));
                    cx.notify();
                })
                .expect("shader window");
            pause(500).await;
            let last = anchor
                .update(cx, |_, window, _| {
                    let image = window.render_to_image().expect("read back text shadow");
                    assert!(
                        image.pixels().any(|p| p[0] > p[2].saturating_add(32)),
                        "missing red text shadow"
                    );
                    hwnd(window)
                })
                .expect("shadow window");
            unsafe {
                PostMessageW(
                    Some(last),
                    WM_SYSCOMMAND,
                    WPARAM(SC_CLOSE as usize),
                    LPARAM(0),
                )
            }
            .expect("post last-window SC_CLOSE");
            posted.set(true);
        })
        .detach();
    });
    assert!(
        posted_last_close.get(),
        "app exited before the last SC_CLOSE"
    );
    let errors = CAPTURE.0.lock().unwrap();
    assert!(errors.is_empty(), "errors closing final window: {errors:?}");
    println!("windows close probe passed, including the final shader window");
}

#[cfg(not(target_os = "windows"))]
fn main() {
    panic!("windows_close requires Windows");
}
