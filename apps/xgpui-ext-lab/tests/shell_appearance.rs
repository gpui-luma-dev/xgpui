//! Exercise the real application override and queued platform updates (#674).
use gpui::{
    WindowAppearance::{Dark, Light},
    prelude::*,
    *,
};
use std::{cell::Cell, rc::Rc, time::Duration};
use xgpui_shell::{ShellApp, ShellOptions, ShellWindowAppearance, SystemAppearance};

#[cfg(target_os = "windows")]
fn check_dwm(window: &Window, expected: WindowAppearance) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::{
        Win32::{
            Foundation::HWND,
            Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute},
        },
        core::BOOL,
    };
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).unwrap().as_raw()
    else {
        panic!("expected HWND")
    };
    let mut dark = BOOL::default();
    // SAFETY: The handle is borrowed from the live window and the output is a BOOL.
    let result = unsafe {
        DwmGetWindowAttribute(
            HWND(handle.hwnd.get() as *mut _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&mut dark as *mut BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
    };
    if result.is_ok() {
        assert_eq!(
            dark.as_bool(),
            matches!(expected, Dark | WindowAppearance::VibrantDark)
        );
    } else {
        eprintln!("DWM dark-mode readback unavailable: {result:?}");
    }
}

fn main() {
    gpui_platform::application().run(|cx| {
        let system = cx.system_appearance();
        let changes =
            cx.observe_system_appearance(|_| panic!("unexpected desktop change during probe"));
        let native_events = Rc::new(Cell::new(0));
        let mut open = |appearance| {
            cx.open_shell_window(
                WindowOptions::default(),
                ShellOptions::default(),
                |window, cx| {
                    let events = native_events.clone();
                    window
                        .observe_window_appearance(move |_, _| events.set(events.get() + 1))
                        .detach();
                    window.set_shell_appearance(Some(appearance), cx);
                    cx.new(|_| EmptyView)
                },
            )
            .unwrap()
        };
        let first = open(Light);
        let second = open(Dark);
        cx.spawn(async move |cx| {
            let _changes = changes;
            for (app, clear) in [
                (Some(Dark), false),
                (Some(Light), false),
                (Some(Dark), true),
                (None, true),
            ] {
                cx.update(|cx| cx.set_window_appearance(app));
                if clear {
                    first
                        .update(cx, |_, window, cx| window.set_shell_appearance(None, cx))
                        .unwrap();
                }
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let fallback = cx.update(|cx| {
                    assert_eq!(cx.system_appearance(), system);
                    if let Some(value) = app {
                        assert_eq!(cx.window_appearance(), value);
                    }
                    cx.window_appearance()
                });
                for (handle, expected) in [
                    (first, if clear { fallback } else { Light }),
                    (second, Dark),
                ] {
                    handle
                        .update(cx, |_, window, cx| {
                            assert_eq!(window.shell_appearance(cx), expected);
                            #[cfg(target_os = "macos")]
                            assert_eq!(window.appearance(), expected);
                            #[cfg(target_os = "windows")]
                            check_dwm(window, expected);
                        })
                        .unwrap();
                }
            }
            #[cfg(target_os = "macos")]
            assert!(native_events.get() > 0);
            println!("Independent shell appearance passed (desktop {system:?})");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
