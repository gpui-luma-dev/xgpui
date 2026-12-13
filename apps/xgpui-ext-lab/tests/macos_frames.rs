//! Real macOS window probe for display-link frame delivery: #284 package 06
//! added it for `CAMetalDisplayLink`; since #583 (D3) macOS 14+ windows are
//! paced by their view's `CADisplayLink` and draw through `nextDrawable`.
//!
//! - An animating window must render at 45 fps or more (the old `nextDrawable`
//!   stall capped animation at 30 fps).
//! - An idle window must stop receiving frames (the link pauses).
//! - `render_to_image` on a live window must succeed (`nextDrawable` aborts
//!   while a display link drives the layer).
//!
//! #583 (package 02, A10) adds checks that pin today's behaviour, so the GPUI
//! 1.32.0 port (`CADisplayLink`, no `setAllowsNextDrawableTimeout(false)`,
//! synchronous draws after native key input) can't silently change it:
//!
//! - A per-window appearance change on an idle window still presents (#565).
//! - Frames resume after the window is ordered out and back in.
//! - The frame rate, idle and live readback checks also hold in
//!   `WindowColorMode::WideGamutSdr` (skipped when the mode is refused).
//! - A native key down posted through AppKit presents a frame within about one
//!   refresh interval.
//!
//! #583 package 07 (the `CADisplayLink` port) adds:
//!
//! - No main-thread stall while animating: the longest gap between rendered
//!   frames stays under 250 ms (a starved `nextDrawable` now times out after
//!   about a second instead of blocking forever).
//! - Pacing follows the display: at least 75% of the reported refresh rate
//!   (90 fps on a 120 Hz display), not every other vsync.
//! - The window's frame source (`App::debug_state`) is a `CADisplayLink` on
//!   macOS 14+, pauses when idle, is inactive while ordered out, and the
//!   first frame after `orderFront` arrives within 500 ms.
//!
//! Frame limits are disabled so CI focus or power state can't throttle it.
//! Exit codes: 0 passed, 1 failed, 2 inconclusive because macOS did not present
//! the window (covered, display asleep, no foreground session); rerun.
#[cfg(target_os = "macos")]
fn main() {
    use gpui::profiler::journal::{
        ForegroundEvent, ForegroundJournalCollector, ForegroundJournalEntry, IntervalBoundary,
    };
    use gpui::{prelude::*, *};
    use objc2::{
        Encode, Encoding, class, msg_send,
        runtime::{AnyObject, Bool},
    };
    use objc2_foundation::NSString;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{
        cell::{Cell, RefCell},
        ptr,
        rc::Rc,
        time::{Duration, Instant},
    };

    struct Probe {
        animate: Rc<Cell<bool>>,
        frames: Rc<RefCell<Vec<Instant>>>,
        key_downs: Rc<RefCell<Vec<Instant>>>,
        focus: FocusHandle,
    }
    impl Render for Probe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.frames.borrow_mut().push(Instant::now());
            let animate = self.animate.get();
            if animate {
                window.request_animation_frame();
            }
            let n = self.frames.borrow().len();
            div()
                .track_focus(&self.focus)
                .size_full()
                .bg(if n.is_multiple_of(2) {
                    rgb(0x224466)
                } else {
                    rgb(0x446622)
                })
                // Key input re-renders the view, so a key down must present a frame.
                .on_key_down(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                    this.key_downs.borrow_mut().push(Instant::now());
                    cx.notify();
                }))
        }
    }

    fn pass(summary: &[String]) -> ! {
        println!("macOS frame delivery probe passed: {}", summary.join("; "));
        std::process::exit(0);
    }
    fn fail(error: String) -> ! {
        eprintln!("macOS frame delivery probe failed: {error}");
        std::process::exit(1);
    }
    fn inconclusive(reason: String) -> ! {
        eprintln!("macOS frame delivery probe inconclusive: {reason}");
        std::process::exit(2);
    }

    /// The window's `NSWindow`, as an address (the window outlives the probe).
    fn ns_window(window: &Window) -> usize {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)
            .expect("window handle")
            .as_raw()
        else {
            panic!("not an AppKit window");
        };
        let view = handle.ns_view.as_ptr() as *mut AnyObject;
        let window: *mut AnyObject = unsafe { msg_send![view, window] };
        window as usize
    }

    /// `NSWindow setAppearance:`, the per-window path #565 covers. `None`
    /// clears the override.
    fn set_ns_appearance(ns_window: usize, name: Option<&str>) {
        unsafe {
            let appearance: *mut AnyObject = match name {
                Some(name) => {
                    let name = NSString::from_str(name);
                    msg_send![class!(NSAppearance), appearanceNamed: &*name]
                }
                None => ptr::null_mut(),
            };
            let _: () = msg_send![ns_window as *mut AnyObject, setAppearance: appearance];
        }
    }

    fn order_out(ns_window: usize) {
        unsafe {
            let _: () =
                msg_send![ns_window as *mut AnyObject, orderOut: ptr::null_mut::<AnyObject>()];
        }
    }

    fn make_key_and_order_front(ns_window: usize) {
        unsafe {
            let _: () = msg_send![
                ns_window as *mut AnyObject,
                makeKeyAndOrderFront: ptr::null_mut::<AnyObject>()
            ];
        }
    }

    fn is_key_window(ns_window: usize) -> bool {
        unsafe {
            let key: Bool = msg_send![ns_window as *mut AnyObject, isKeyWindow];
            key.as_bool()
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    /// Posts a real `NSEvent` key down and key up for "a" to AppKit's event
    /// queue. `NSApplication` dequeues and dispatches it like hardware input
    /// (`sendEvent:`, `performKeyEquivalent:`, then the first responder's
    /// `keyDown:`), unlike GPUI's synthetic `Window::dispatch_event`.
    fn post_key(ns_window: usize) {
        unsafe {
            let window_number: isize = msg_send![ns_window as *mut AnyObject, windowNumber];
            let process_info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            let characters = NSString::from_str("a");
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            // NSEventTypeKeyDown = 10, NSEventTypeKeyUp = 11; kVK_ANSI_A = 0.
            for event_type in [10usize, 11usize] {
                let timestamp: f64 = msg_send![process_info, systemUptime];
                let event: *mut AnyObject = msg_send![
                    class!(NSEvent),
                    keyEventWithType: event_type,
                    location: CGPoint { x: 0., y: 0. },
                    modifierFlags: 0usize,
                    timestamp: timestamp,
                    windowNumber: window_number,
                    context: ptr::null_mut::<AnyObject>(),
                    characters: &*characters,
                    charactersIgnoringModifiers: &*characters,
                    isARepeat: Bool::NO,
                    keyCode: 0u16
                ];
                assert!(!event.is_null(), "NSEvent keyEventWithType returned nil");
                let _: () = msg_send![app, postEvent: event, atStart: Bool::NO];
            }
        }
    }

    /// Presents of one window, read from GPUI's foreground journal: a drawn
    /// frame (`IntervalBoundary::Presented`) or a re-present of the existing
    /// scene without a draw (`ForegroundEvent::Present`, what #565 forces).
    struct Presents {
        collector: ForegroundJournalCollector,
        window_id: WindowId,
        /// (present end, whether a new frame was drawn for it)
        log: Vec<(Instant, bool)>,
        lost: u64,
    }
    impl Presents {
        fn drain(&mut self) {
            let drained = self.collector.collect_unseen();
            self.lost += drained.lost;
            for entry in drained.entries {
                match entry {
                    ForegroundJournalEntry::Boundary(IntervalBoundary::Presented(presented))
                        if presented.presentation.window_id == self.window_id =>
                    {
                        self.log.push((presented.presentation.present_end, true));
                    }
                    ForegroundJournalEntry::Event(ForegroundEvent::Present(timing))
                        if timing.window_id == self.window_id =>
                    {
                        self.log.push((timing.present_end, false));
                    }
                    _ => {}
                }
            }
        }
        /// (drawn, re-presented) presents that ended at or after `since`.
        fn since(&mut self, since: Instant) -> (usize, usize) {
            self.drain();
            let recent = self.log.iter().filter(|(at, _)| *at >= since);
            let drawn = recent.clone().filter(|(_, drawn)| *drawn).count();
            (drawn, recent.count() - drawn)
        }
        /// The first drawn frame presented at or after `since`.
        fn first_drawn_after(&mut self, since: Instant) -> Option<Instant> {
            self.drain();
            self.log
                .iter()
                .filter(|(at, drawn)| *drawn && *at >= since)
                .map(|(at, _)| *at)
                .min()
        }
    }

    gpui_platform::application().run(move |cx| {
        let animate = Rc::new(Cell::new(true));
        let frames: Rc<RefCell<Vec<Instant>>> = Rc::default();
        let key_downs: Rc<RefCell<Vec<Instant>>> = Rc::default();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(80.), px(80.)),
                        size(px(480.), px(320.)),
                    ))),
                    inactive_frame_interval: None,
                    low_power_frame_interval: None,
                    thermal_frame_interval: None,
                    ..Default::default()
                },
                {
                    let (animate, frames, key_downs) =
                        (animate.clone(), frames.clone(), key_downs.clone());
                    move |window, cx| {
                        cx.new(|cx| {
                            let focus = cx.focus_handle();
                            focus.focus(window, cx);
                            Probe {
                                animate,
                                frames,
                                key_downs,
                                focus,
                            }
                        })
                    }
                },
            )
            .expect("open real macOS window");
        cx.activate(true);
        let collector = cx.foreground_journal().collector();
        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let sleep = move |ms| executor.timer(Duration::from_millis(ms));
            let count_since = |since: Instant| frames.borrow().iter().filter(|t| **t >= since).count();
            let mut presents = Presents {
                collector,
                window_id: window.window_id(),
                log: Vec::new(),
                lost: 0,
            };
            let mut summary = Vec::new();

            // 0. Wait for the first frame. A freshly built binary's first window can
            //    take seconds to appear, which must not count as a slow frame rate.
            let mut waited = 0;
            while frames.borrow().is_empty() {
                if waited >= 15_000 {
                    fail("the window never rendered a frame in 15 s".into());
                }
                sleep(100).await;
                waited += 100;
            }
            let ns = window
                .update(cx, |_, window, _| ns_window(window))
                .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));

            // Whether macOS reports the window as presented (`NSWindow.occlusionState`).
            // Hidden runner windows get throttled or no display-link frames at all.
            let visible = |cx: &mut AsyncApp| {
                window
                    .update(cx, |_, window, _| window.is_visible())
                    .unwrap_or(false)
            };
            let screenshot = |cx: &mut AsyncApp| -> Result<String, String> {
                window
                    .update(cx, |_, window, _| window.render_to_image())
                    .map_err(|e| format!("window gone: {e:#}"))
                    .and_then(|result| result.map_err(|e| format!("render_to_image failed: {e:#}")))
                    .and_then(|image| {
                        if image.width() == 0 || image.height() == 0 {
                            Err("render_to_image returned an empty image".into())
                        } else {
                            Ok(format!("{}x{}", image.width(), image.height()))
                        }
                    })
            };
            // Restart animation from an idle window: the view only requests
            // animation frames while rendering.
            let start_animating = |cx: &mut AsyncApp| {
                animate.set(true);
                window
                    .update(cx, |_, window, _| window.refresh())
                    .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));
            };

            // The window's frame source from `App::debug_state` (diagnostic
            // layout; this probe pins it for the #583 port).
            let window_id = window.window_id().as_u64();
            let frame_source = move |cx: &mut AsyncApp| -> serde_json::Value {
                let state = cx.update(|cx| cx.debug_state());
                state["windows"]
                    .as_array()
                    .and_then(|windows| windows.iter().find(|w| w["id"] == window_id))
                    .map(|w| w["platform"]["frame_source"].clone())
                    .unwrap_or(serde_json::Value::Null)
            };
            let macos_14 = {
                let source = frame_source(cx);
                match source["kind"].as_str() {
                    Some("CADisplayLink") => true,
                    Some("CVDisplayLink") => false,
                    _ => fail(format!("unexpected frame source {source}")),
                }
            };
            summary.push(format!(
                "frame source {}",
                if macos_14 { "CADisplayLink" } else { "CVDisplayLink" }
            ));
            let display_rate = window
                .update(cx, |_, window, cx| window.refresh_interval(cx))
                .ok()
                .flatten()
                .map(|interval| 1.0 / interval.as_secs_f64());
            let max_gap_since = |since: Instant| {
                let frames = frames.borrow();
                let recent: Vec<_> = frames.iter().filter(|t| **t >= since).collect();
                recent
                    .windows(2)
                    .map(|pair| pair[1].duration_since(*pair[0]))
                    .max()
                    .unwrap_or_default()
            };

            // 1. Animate: warm up, then measure two seconds, sampling visibility.
            //    `label` names the check in failures.
            macro_rules! measure_animation {
                ($label:expr) => {{
                    sleep(750).await;
                    let start = Instant::now();
                    let mut hidden_samples = 0;
                    for _ in 0..20 {
                        sleep(100).await;
                        presents.drain();
                        if !visible(cx) {
                            hidden_samples += 1;
                        }
                    }
                    let animated = count_since(start);
                    let fps = animated as f64 / start.elapsed().as_secs_f64();
                    if animated == 0 || hidden_samples > 0 {
                        // macOS throttles or stops display-link updates for windows
                        // that aren't presented (covered, display asleep, screen
                        // locked, no foreground session), on both the Metal and
                        // CVDisplayLink paths: the environment, not frame pacing.
                        // The screenshot must still work; the frame rate is
                        // inconclusive, which exit code 2 tells the workflow. A low
                        // rate while the window stays visible still fails.
                        match screenshot(cx) {
                            Ok(size) => inconclusive(format!(
                                "{}: {animated} frames in 2 s while the window was hidden for {hidden_samples} of 20 samples; live screenshot {size} worked",
                                $label
                            )),
                            Err(error) => fail(format!("{}: {error}", $label)),
                        }
                    }
                    if fps < 45.0 {
                        fail(format!(
                            "{}: animation ran at {fps:.1} fps ({animated} frames in 2 s) with the window visible throughout; expected the display rate, not a ~30 fps cap",
                            $label
                        ));
                    }
                    // #583 package 07: a drawable stall now times out after
                    // about a second on the main thread instead of blocking.
                    let max_gap = max_gap_since(start);
                    if max_gap > Duration::from_millis(250) {
                        fail(format!(
                            "{}: the main thread stalled for {:.0} ms between animation frames (nextDrawable timeout?); frame source {}",
                            $label,
                            max_gap.as_secs_f64() * 1000.0,
                            frame_source(cx)
                        ));
                    }
                    if let Some(rate) = display_rate
                        && fps < rate * 0.75
                    {
                        fail(format!(
                            "{}: animation ran at {fps:.1} fps on a {rate:.0} Hz display; expected at least 75% of the display rate",
                            $label
                        ));
                    }
                    fps
                }};
            }
            // 2. Idle: stop requesting frames; renders must stop.
            macro_rules! measure_idle {
                ($label:expr) => {{
                    animate.set(false);
                    sleep(500).await;
                    let idle_start = Instant::now();
                    sleep(1500).await;
                    let idle = count_since(idle_start);
                    if idle > 2 {
                        fail(format!("{}: idle window kept rendering: {idle} frames in 1.5 s", $label));
                    }
                    // The view link pauses after an idle tick but stays active.
                    if macos_14 {
                        let source = frame_source(cx);
                        if source["paused"] != true || source["active"] != true {
                            fail(format!(
                                "{}: an idle visible window's CADisplayLink should be active and paused: {source}",
                                $label
                            ));
                        }
                    }
                    idle
                }};
            }

            let fps = measure_animation!("default color mode");
            let idle = measure_idle!("default color mode");
            // 3. Screenshot a live, display-link-driven window.
            let size = screenshot(cx).unwrap_or_else(|e| fail(e));
            summary.push(format!(
                "{fps:.1} fps animating, {idle} frames idle, live screenshot {size}"
            ));

            // 4. #583 A10, pins #565 for the port (D3): an appearance change on an
            //    idle window must present a frame once AppKit has applied it. The
            //    view does not observe appearance, so nothing is dirty: without
            //    #565's `present_on_next_frame` the `displayLayer:` draw presents
            //    nothing and the window stays idle. Both directions are checked;
            //    dark to light was the stale one.
            {
                let mut quiet_since = Instant::now();
                sleep(500).await;
                let mut waited = 0;
                while presents.since(quiet_since) != (0, 0) {
                    if waited >= 3000 {
                        fail(format!(
                            "appearance (#565): the idle window kept presenting before the change: {:?} (drawn, re-presented) in the last 500 ms",
                            presents.since(quiet_since)
                        ));
                    }
                    quiet_since = Instant::now();
                    sleep(500).await;
                    waited += 500;
                }
                let current = window
                    .update(cx, |_, window, _| window.appearance())
                    .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));
                let dark = matches!(current, WindowAppearance::Dark | WindowAppearance::VibrantDark);
                let names = if dark {
                    ["NSAppearanceNameAqua", "NSAppearanceNameDarkAqua"]
                } else {
                    ["NSAppearanceNameDarkAqua", "NSAppearanceNameAqua"]
                };
                let mut results = Vec::new();
                for name in names {
                    let changed_at = Instant::now();
                    set_ns_appearance(ns, Some(name));
                    sleep(500).await;
                    if !visible(cx) {
                        set_ns_appearance(ns, None);
                        inconclusive(format!("appearance (#565): the window was hidden after switching to {name}"));
                    }
                    let (drawn, represented) = presents.since(changed_at);
                    if drawn + represented == 0 {
                        set_ns_appearance(ns, None);
                        fail(format!(
                            "appearance (#565): switching the idle window to {name} presented no frame in 500 ms; AppKit's title-bar backdrop keeps the old appearance until the next input"
                        ));
                    }
                    // It must still go idle afterwards.
                    let settled_at = Instant::now();
                    sleep(1000).await;
                    let after = presents.since(settled_at);
                    if after.0 + after.1 > 2 {
                        set_ns_appearance(ns, None);
                        fail(format!(
                            "appearance (#565): the window kept presenting after switching to {name}: {after:?} (drawn, re-presented) in 1 s"
                        ));
                    }
                    results.push(format!("{name}: {drawn} drawn + {represented} re-presented"));
                }
                set_ns_appearance(ns, None);
                sleep(500).await;
                summary.push(format!("idle appearance changes presented ({})", results.join(", ")));
            }

            // 5. #583 A10, pins for the port (D3): a native key down on an idle
            //    window, whose view re-renders on key input, must present a frame
            //    within about one refresh interval. The port draws synchronously
            //    after keyDown/performKeyEquivalent, which also satisfies this.
            {
                make_key_and_order_front(ns);
                cx.update(|cx| cx.activate(true));
                sleep(500).await;
                if !is_key_window(ns) || !visible(cx) {
                    inconclusive("native key down: the window could not be made key and visible".into());
                }
                let refresh = window
                    .update(cx, |_, window, cx| window.refresh_interval(cx))
                    .ok()
                    .flatten()
                    .unwrap_or(Duration::from_micros(16_667));
                let slack = Duration::from_millis(8);
                let mut latencies = Vec::new();
                for press in 0..5 {
                    let before = key_downs.borrow().len();
                    post_key(ns);
                    let mut waited = 0;
                    while key_downs.borrow().len() == before {
                        if waited >= 1000 {
                            if !is_key_window(ns) {
                                inconclusive(format!(
                                    "native key down {press}: the window lost key status, so AppKit did not route the event"
                                ));
                            }
                            fail(format!(
                                "native key down {press}: the posted NSEvent never reached the focused view in 1 s"
                            ));
                        }
                        sleep(10).await;
                        waited += 10;
                    }
                    let handled_at = key_downs.borrow()[before];
                    sleep(250).await;
                    let Some(presented_at) = presents.first_drawn_after(handled_at) else {
                        fail(format!(
                            "native key down {press}: no frame presented within 250 ms of the key handler"
                        ));
                    };
                    latencies.push(presented_at.duration_since(handled_at));
                    // Let the window go idle again before the next press.
                    sleep(250).await;
                }
                let mut sorted = latencies.clone();
                sorted.sort();
                let median = sorted[sorted.len() / 2];
                let worst = sorted[sorted.len() - 1];
                let ms = |d: Duration| format!("{:.1}", d.as_secs_f64() * 1000.0);
                let all = latencies.iter().map(|d| ms(*d)).collect::<Vec<_>>().join(", ");
                if median > refresh + slack {
                    fail(format!(
                        "native key down: median key-to-present latency {} ms exceeds one refresh interval ({} ms) + {} ms slack; all: [{all}] ms",
                        ms(median),
                        ms(refresh),
                        ms(slack)
                    ));
                }
                if worst > refresh * 4 + slack {
                    fail(format!(
                        "native key down: worst key-to-present latency {} ms exceeds four refresh intervals ({} ms each) + {} ms; all: [{all}] ms",
                        ms(worst),
                        ms(refresh),
                        ms(slack)
                    ));
                }
                summary.push(format!(
                    "native key down presented in [{all}] ms (refresh {} ms)",
                    ms(refresh)
                ));
            }

            // 6. #583 A10, pins for the port (D3): frames resume after the window
            //    is ordered out and back in while animating.
            {
                start_animating(cx);
                sleep(500).await;
                order_out(ns);
                sleep(750).await;
                let hidden_at = Instant::now();
                sleep(500).await;
                let while_hidden = count_since(hidden_at);
                if macos_14 {
                    let source = frame_source(cx);
                    if source["active"] != false || source["paused"] != true {
                        fail(format!(
                            "orderOut: an ordered-out window's CADisplayLink should be stopped: {source}"
                        ));
                    }
                }
                let ordered_in_at = Instant::now();
                make_key_and_order_front(ns);
                cx.update(|cx| cx.activate(true));
                let mut waited = 0;
                while count_since(ordered_in_at) == 0 {
                    if waited >= 500 {
                        if !visible(cx) {
                            inconclusive("orderFront: the window was not visible again within 500 ms".into());
                        }
                        fail(format!(
                            "orderFront: no frame within 500 ms of ordering the animating window back in; frame source {}",
                            frame_source(cx)
                        ));
                    }
                    sleep(10).await;
                    waited += 10;
                }
                let first_frame_ms = waited;
                let fps = measure_animation!("after orderOut/orderFront");
                let idle = measure_idle!("after orderOut/orderFront");
                summary.push(format!(
                    "resumed at {fps:.1} fps after orderOut (first frame within {first_frame_ms} ms; {while_hidden} frames in 500 ms while ordered out), {idle} frames idle"
                ));
            }

            // 7. #583 A10, pins for the port (D3): the frame rate, idle and live
            //    readback checks in WideGamutSdr, whose layer is reconfigured for
            //    extended-range Float16 drawables.
            {
                let status = window
                    .update(cx, |_, window, _| window.set_color_mode(WindowColorMode::WideGamutSdr))
                    .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));
                match status {
                    Err(error) => {
                        println!("macOS frame delivery probe: WideGamutSdr skipped, the window refused it: {error:#}");
                        summary.push(format!("WideGamutSdr skipped ({error:#})"));
                    }
                    Ok(status) => {
                        start_animating(cx);
                        let fps = measure_animation!("WideGamutSdr");
                        let idle = measure_idle!("WideGamutSdr");
                        let size = screenshot(cx).unwrap_or_else(|e| fail(format!("WideGamutSdr: {e}")));
                        summary.push(format!(
                            "WideGamutSdr ({status:?}): {fps:.1} fps animating, {idle} frames idle, live screenshot {size}"
                        ));
                        window
                            .update(cx, |_, window, _| window.set_color_mode(WindowColorMode::Default))
                            .unwrap_or_else(|e| fail(format!("window gone: {e:#}")))
                            .unwrap_or_else(|e| fail(format!("switching back to Default failed: {e:#}")));
                    }
                }
            }

            if presents.lost > 0 {
                summary.push(format!("{} journal entries lost", presents.lost));
            }
            // Report and exit here: on macOS `quit` terminates the process, so
            // code after `run` never executes and could not fail the test.
            pass(&summary);
        })
        .detach();
    });
    panic!("macOS probe ended without a verdict");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("macos_frames requires macOS");
}
