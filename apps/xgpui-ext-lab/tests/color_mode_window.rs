//! Real-window probe: a color-mode change requested from `defer_in` inside `render`
//! takes effect and redraws without input (#284).
//!
//! Those callbacks run while the Windows backend is still inside `draw_window`. The
//! backend used to refuse the change there ("cannot change color mode during a
//! Windows draw/transition"), so an app that switches to SDR for captured effects
//! retried every frame and showed its placeholder until a focus change. The request
//! is now queued and applied by the next frame.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn main() {
    use gpui::{prelude::*, *};
    use std::{cell::RefCell, rc::Rc, time::Duration};

    #[derive(Default)]
    struct Log {
        calls: Vec<Result<WindowColorStatus, String>>,
        renders_seeing_wide: usize,
        renders_seeing_default: usize,
    }
    struct Probe {
        log: Rc<RefCell<Log>>,
        pending: bool,
    }
    impl Render for Probe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let status = window.color_status();
            let effective = status.effective();
            // Refusal is terminal. Never retry an unsupported request on every redraw.
            let target = {
                let mut log = self.log.borrow_mut();
                match log.calls.as_slice() {
                    [] => Some(WindowColorMode::WideGamutSdr),
                    [Ok(_)] if effective == WindowColorMode::WideGamutSdr => {
                        log.renders_seeing_wide += 1;
                        Some(WindowColorMode::Default)
                    }
                    [Err(_)] | [Ok(_), Ok(_)] if effective == WindowColorMode::Default => {
                        log.renders_seeing_default += 1;
                        None
                    }
                    _ => None,
                }
            };
            // Same shape as xgpui-luma's shell: request from a deferred callback,
            // advance only after observing the requested mode.
            // A Wayland window draws before its first configure. Wait for
            // output entry before switching back so a P3 buffer is submitted.
            #[cfg(target_os = "linux")]
            if target == Some(WindowColorMode::Default) && window.display(cx).is_none() {
                window.request_animation_frame();
                return div().size_full().bg(rgb(0x0000ff));
            }
            if let Some(target) = target
                && !self.pending
            {
                self.pending = true;
                cx.defer_in(window, move |this, window, cx| {
                    #[cfg(target_os = "linux")]
                    if target == WindowColorMode::Default {
                        let frame = window.render_to_linear_p3().expect("wide Wayland capture");
                        let width = frame.size.width.0 as usize;
                        let center =
                            frame.pixels[(frame.size.height.0 as usize / 2) * width + width / 2];
                        // Linear sRGB blue maps to approximately 0.9105 in the P3 blue channel.
                        assert!(
                            matches!(center, [_, _, 0x3b40..=0x3b55, 0x3c00]),
                            "{center:x?}"
                        );
                    } else {
                        assert!(window.render_to_linear_p3().is_err());
                    }
                    let result = window.set_color_mode(target);
                    eprintln!("set_color_mode({target:?}): {result:?}");
                    this.log
                        .borrow_mut()
                        .calls
                        .push(result.map_err(|error| format!("{error:#}")));
                    this.pending = false;
                    cx.notify();
                });
            }
            div()
                .size_full()
                .bg(if effective == WindowColorMode::Default {
                    rgb(0x00ff00)
                } else {
                    rgb(0x0000ff)
                })
        }
    }

    fn report(result: Result<String, String>) -> ! {
        match result {
            Ok(summary) => {
                println!("color mode window probe passed: {summary}");
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("color mode window probe failed: {error}");
                std::process::exit(1);
            }
        }
    }

    gpui_platform::application().run(move |cx| {
        let log: Rc<RefCell<Log>> = Rc::default();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(80.), px(80.)),
                        size(px(240.), px(160.)),
                    ))),
                    ..Default::default()
                },
                {
                    let log = log.clone();
                    move |_, cx| {
                        cx.new(|_| Probe {
                            log,
                            pending: false,
                        })
                    }
                },
            )
            .expect("open real window");
        cx.activate(true);
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3000))
                .await;
            let status = match window.update(cx, |_, window, _| window.color_status()) {
                Ok(status) => status,
                Err(error) => report(Err(format!("window gone: {error:#}"))),
            };
            let effective = status.effective();
            let log = log.borrow();
            let failures: Vec<_> = log.calls.iter().filter_map(|c| c.as_ref().err()).collect();
            let summary = format!(
                "requests={}, refused={}, final={effective:?}, wide frames={}, default frames={}",
                log.calls.len(),
                failures.len(),
                log.renders_seeing_wide,
                log.renders_seeing_default
            );
            if let [Err(error)] = log.calls.as_slice()
                && log.renders_seeing_default > 0
                && !status.supports_wide_gamut_sdr()
                && effective == WindowColorMode::Default
                && !status.is_pending()
            {
                report(Ok(format!(
                    "skipped, wide SDR unavailable: {error}; {summary}"
                )));
            }
            if let Some(error) = failures.first() {
                report(Err(format!(
                    "a deferred request was refused ({error}): {summary}"
                )));
            }
            if log.renders_seeing_wide == 0 {
                report(Err(format!("no frame rendered in wide SDR: {summary}")));
            }
            if effective != WindowColorMode::Default || status.is_pending() {
                report(Err(format!(
                    "the switch back to Default never applied: {summary}"
                )));
            }
            if log.renders_seeing_default == 0 {
                report(Err(format!(
                    "no frame rendered after the switch: {summary}"
                )));
            }
            report(Ok(summary));
        })
        .detach();
    });
    panic!("color mode window probe ended without a verdict");
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn main() {
    panic!("color_mode_window requires Windows or Linux");
}
