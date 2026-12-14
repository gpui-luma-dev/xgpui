//! A cloaked window reports `Hidden` and resumes drawing when uncloaked (#583, zed#67387).
//!
//! DWM cloaks windows on other virtual desktops without changing their shown
//! state, and sends them no message. The vsync thread notices the change and
//! posts `WM_GPUI_PRESENTABILITY_CHANGED`. Upstream numbered that message
//! `WM_USER + 11`, which xgpui already used, so a collision either loses this
//! report or the system-cursor refresh. This cloaks a live window with
//! `DWMWA_CLOAK`, which an app may apply to its own top-level windows, and
//! checks the visibility reports and that frames resume afterwards.
#[cfg(target_os = "windows")]
fn main() {
    use gpui::{prelude::*, *};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{cell::RefCell, rc::Rc, time::Duration};
    use windows::Win32::{
        Foundation::{HWND, TRUE},
        Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
    };
    use windows::core::BOOL;

    struct Counter(Rc<RefCell<u32>>);
    impl Render for Counter {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            *self.0.borrow_mut() += 1;
            div().size_full().bg(rgb(0x2050a0))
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

    fn cloak(hwnd: HWND, cloaked: bool) {
        let value: BOOL = if cloaked { TRUE } else { BOOL(0) };
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&raw const value).cast(),
                std::mem::size_of::<BOOL>() as u32,
            )
        }
        .expect("DWMWA_CLOAK");
    }

    let finished = Rc::new(RefCell::new(false));
    let done = finished.clone();
    gpui_platform::application().run(move |cx| {
        let renders = Rc::new(RefCell::new(0));
        let reports = Rc::new(RefCell::new(Vec::new()));
        let view_renders = renders.clone();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(80.), px(80.)),
                        size(px(240.), px(160.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Counter(view_renders)),
            )
            .expect("open real window");
        let observed = reports.clone();
        window
            .update(cx, |_, window, _| {
                window
                    .observe_window_visibility(move |visibility, _, _| {
                        observed.borrow_mut().push(visibility);
                    })
                    .detach();
            })
            .expect("observe visibility");
        cx.activate(true);

        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let pause = |ms| executor.timer(Duration::from_millis(ms));
            pause(800).await;
            let handle = window
                .update(cx, |_, window, _| {
                    assert!(window.is_visible(), "shown window should start visible");
                    hwnd(window)
                })
                .expect("window");

            let first_report = reports.borrow().len();
            cloak(handle, true);
            pause(500).await;
            window
                .update(cx, |_, window, _| {
                    assert_eq!(
                        window.visibility(),
                        WindowVisibility::Hidden,
                        "cloaking should report Hidden; reports: {:?}",
                        reports.borrow()
                    );
                })
                .expect("window");

            cloak(handle, false);
            pause(500).await;
            let before = *renders.borrow();
            window
                .update(cx, |_, window, cx| {
                    assert_eq!(
                        window.visibility(),
                        WindowVisibility::Visible,
                        "uncloaking should report Visible; reports: {:?}",
                        reports.borrow()
                    );
                    cx.notify();
                })
                .expect("window");
            pause(500).await;
            assert!(
                *renders.borrow() > before,
                "frames did not resume after uncloaking"
            );
            assert_eq!(
                reports.borrow()[first_report..],
                [WindowVisibility::Hidden, WindowVisibility::Visible],
                "one report per change"
            );
            *done.borrow_mut() = true;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert!(*finished.borrow(), "app exited before the probe finished");
    println!("windows presentability probe passed");
}

#[cfg(not(target_os = "windows"))]
fn main() {
    panic!("windows_presentability requires Windows");
}
