//! Real macOS window probe for native views (#583 package 08): GPUI 1.32.0
//! composites AppKit views beneath the window's GPUI content (zed#67311,
//! zed#67316, zed#67686).
//!
//! The window holds four native views:
//!
//! - N1, an `NSTextField` with a solid background, inside a rounded GPUI
//!   scroll view, over a red quad painted before it;
//! - N2, a solid `NSBox` that overlaps N1, is painted after it, and moves while
//!   animating. It doesn't accept first responder;
//! - N3, a probe view (an `NSView` subclass) that fills itself with a solid
//!   color, records the mouse and keys it is given, uses "q", performs cmd-J
//!   as a key equivalent, passes every other key up as a web view does, and
//!   sets an open-hand cursor over itself. A hover-only GPUI element and a
//!   GPUI element that stops propagation lie over parts of it;
//! - N4, a solid `NSBox` painted inside a `paint_layer` over a red quad, beside
//!   a quad the layer paints and a later quad covers.
//!
//! Pixels are read from the window server (`CGWindowListCreateImage` of the
//! window's content), not `render_to_image`, which leaves the native views'
//! openings transparent. Everything else is read from AppKit (view frames,
//! `isHidden`, subview order, `hitTest:`, first responder, the layer's
//! `isOpaque`, the window's background color, `NSCursor.currentCursor`), so
//! the probe needs no native-view debug state from GPUI (#583 N12).
//!
//! 1. Layout: each view's frame equals its element's bounds and its container
//!    equals those bounds clipped to the content mask, within two frames of a
//!    change; the containers sit below GPUI's view, in paint order.
//! 2. Compositing: each view's color shows where it is uncovered; GPUI content
//!    painted before it never shows (also inside a `paint_layer`); content
//!    painted after it covers it (also after the layer that holds it). The
//!    layer is non-opaque while a view shows.
//! 3. Hit testing: `hitTest:` finds the view where it is uncovered, GPUI's view
//!    where a GPUI element painted after it blocks the mouse, and the front view
//!    where two overlap. A hover-only element doesn't block.
//! 4. Scrolling: the frame follows the scroll offset, the container is clipped
//!    to the scroll view, and a view scrolled out is hidden, then shown again.
//! 5. Paint order: swapping the paint order of N1 and N2 swaps their subviews.
//! 6. Painted twice: only the first occurrence shows, and the second doesn't
//!    block the mouse.
//! 7. Captured layer: a view inside a layer effect is hidden and frames go on.
//! 8. Mouse: clicks on uncovered views reach them and focus their handles; an
//!    occluding cover keeps the click; an element that stops propagation keeps
//!    the press, drag and release; a hover-only element doesn't block; GPUI is
//!    told of every release of a button pressed in a view.
//! 9. Cursor: GPUI's cursor over GPUI content, the view's own cursor over an
//!    uncovered view, and an app-set system cursor over both. This moves the
//!    real pointer and puts it back afterwards.
//! 10. Keyboard: typing reaches the focused field only; reserved bindings (cmd-K,
//!     Tab, Shift-Tab, and both keys of a reserved two-key binding) apply
//!     before the view and never reach it; GPUI bindings work while GPUI has
//!     keyboard input; a view that passes keys up has them dispatched to GPUI,
//!     is offered key equivalents before GPUI's ordinary bindings, and a key it
//!     leaves draws a GPUI frame (latency reported); a view that refuses first
//!     responder leaves keys with GPUI.
//! 11. Composition: a click in GPUI's content ends a composition in GPUI's
//!     input (#621), as does focusing the field.
//! 12. Hiding: an unpainted view is hidden, stays attached, gives up keyboard
//!     input, and takes it back when painted again while still focused.
//! 13. Background: the window background is the color of the view painted last
//!     that has one, and resets on a transparent appearance.
//! 14. Resize: frames follow a window resize.
//! 15. Frames: with all views shown and N2 moving every frame, at least 45 fps
//!     and 75% of the display rate with no gap over 250 ms (the macos_frames
//!     thresholds); an idle window with native views draws no frames; the layer
//!     is opaque again after a scene without native views.
//! 16. WideGamutSdr: refused while a native view is attached; accepted after the
//!     last handle drops (where the display allows it), and `NativeView::new`
//!     then fails in that window. Both errors carry `WIDE_SDR_REFUSAL`.
//! 17. Removal: dropping the last handle removes the view and its container,
//!     also while the view has keyboard input.
//! 18. Closing a window whose native view has keyboard input, through
//!     `performClose:` and `remove_window()`, detaches the view.
//!
//! No error may be logged, and no render may fail.
//!
//! Exit codes, as macos_frames: 0 passed, 1 failed, 2 inconclusive because
//! macOS did not present the window or make it key, window-server capture was
//! unavailable, or the cursor didn't follow a moved pointer (rerun).
#[cfg(target_os = "macos")]
fn main() {
    use gpui::{prelude::*, *};
    use gpui_macos::system_cursor::MacSystemCursor;
    use objc2::{
        Encode, Encoding, class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
        sel,
    };
    use objc2_foundation::NSString;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{
        cell::{Cell, RefCell},
        ffi::c_void,
        ops::Range,
        ptr::{self, NonNull},
        rc::Rc,
        sync::Mutex,
        time::{Duration, Instant},
    };
    use xgpui_shader::{LayerEffect, painted};

    /// Part of both WideGamutSdr refusals: `Window::set_color_mode` while a
    /// native view is attached, and `NativeView::new` in a WideGamutSdr window.
    const WIDE_SDR_REFUSAL: &str = "native views require the Default color mode";
    /// The class GPUI puts each native view inside.
    const CONTAINER_CLASS: &std::ffi::CStr = c"GPUINativeViewContainer";
    /// Per-channel tolerance for window-server pixels.
    const TOLERANCE: u8 = 10;

    // ---- Layout, in GPUI points from the top left of the content ----------

    const WINDOW: (f32, f32) = (640., 480.);
    const ROOT_BG: u32 = 0x203040;
    const SCROLL_BG: u32 = 0x304050;
    const UNDER_VIEW: u32 = 0xff0000; // painted before a view: must never show
    const COVER: u32 = 0x00ff00; // painted after N1: covers it
    const BOX_BG: u32 = 0x505050;
    const N1_COLOR: u32 = 0xf0e0c0;
    const N2_COLOR: u32 = 0x2060c0;
    const N3_COLOR: u32 = 0xc08020;
    const N4_COLOR: u32 = 0x8040a0;
    const LAYER_QUAD: u32 = 0xffaa00; // painted in N4's layer, beside N4
    const AFTER_LAYER: u32 = 0x00e0e0; // painted after N4's layer, over LAYER_QUAD
    const TWICE_BG: u32 = 0x704010; // under N4's second occurrence
    /// The scroll view: left, top, height; its width is half the window.
    const SCROLL: (f32, f32, f32) = (40., 40., 220.);
    const SPACER: f32 = 60.;
    const N1_HEIGHT: f32 = 100.;
    /// N2: top, width, height; its left moves while animating.
    const N2: (f32, f32, f32) = (150., 120., 80.);
    const N2_LEFT: f32 = 300.;
    const COVER_RECT: (f32, f32, f32) = (200., 110., 40.);
    const BOX_RECT: (f32, f32, f32, f32) = (40., 300., 200., 60.);
    /// N4's layer; N4 and the layer's own quad are inside it.
    const LAYER_RECT: (f32, f32, f32, f32) = (470., 40., 140., 100.);
    const N4_RECT: (f32, f32, f32, f32) = (480., 50., 60., 60.);
    const LAYER_QUAD_RECT: (f32, f32, f32, f32) = (560., 50., 40., 60.);
    const AFTER_LAYER_RECT: (f32, f32, f32, f32) = (570., 60., 20., 20.);
    const TWICE_RECT: (f32, f32, f32, f32) = (480., 160., 60., 40.);
    const N3_RECT: (f32, f32, f32, f32) = (300., 300., 160., 80.);
    const HOVER_ONLY_RECT: (f32, f32, f32, f32) = (300., 300., 40., 80.);
    const KEEPER_RECT: (f32, f32, f32, f32) = (420., 300., 40., 40.);

    const CONTEXT: &str = "NativeViewsProbe";
    actions!(
        native_views_probe,
        [Reserved, Ordinary, NextField, PreviousField, Chord]
    );

    /// Records every warning and error the backend logs (as macos_close).
    struct Capture(Mutex<Vec<String>>);
    impl log::Log for Capture {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Warn
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                let line = format!("{} {}: {}", record.level(), record.target(), record.args());
                eprintln!("{line}");
                let message = record.args().to_string();
                if record.level() == log::Level::Error || message.contains("failed to render") {
                    self.0.lock().unwrap().push(line);
                }
            }
        }
        fn flush(&self) {}
    }
    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));
    log::set_logger(&CAPTURE).expect("install the capturing logger");
    log::set_max_level(log::LevelFilter::Warn);

    #[derive(Default)]
    struct Log {
        /// Keys dispatched to the GPUI box while it is focused.
        gpui_keys: Vec<String>,
        /// Keys dispatched anywhere in the window (the root's key handler).
        root_keys: Vec<String>,
        /// Mouse events GPUI was told of: "down Left", "up Right", "drag".
        gpui_mouse: Vec<String>,
        reserved: usize,
        ordinary: usize,
        next: usize,
        previous: usize,
        chord: usize,
        cover_presses: usize,
        keeper_presses: usize,
        box_presses: usize,
        marked: Option<String>,
        unmarks: usize,
    }

    type BoundsCell = Rc<Cell<Option<Bounds<Pixels>>>>;

    struct Probe {
        n1: Option<NativeView>,
        n2: Option<NativeView>,
        n3: Option<NativeView>,
        n4: Option<NativeView>,
        show: [bool; 4],
        n2_in_front: bool,
        n2_captured: bool,
        n4_twice: bool,
        n2_left: f32,
        /// Frames to request after the next one, so a change is followed by two.
        extra_frames: usize,
        scroll: ScrollHandle,
        bounds: [BoundsCell; 4],
        box_focus: FocusHandle,
        log: Rc<RefCell<Log>>,
        frames: Rc<RefCell<Vec<Instant>>>,
        animate: Rc<Cell<bool>>,
    }

    /// Records an element's bounds at prepaint.
    fn bounds_recorder(cell: BoundsCell) -> impl IntoElement {
        canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    fn rect_div((x, y, w, h): (f32, f32, f32, f32)) -> Div {
        div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
    }

    /// Paints its child inside `Window::paint_layer`.
    struct InLayer(AnyElement);
    impl Element for InLayer {
        type RequestLayoutState = ();
        type PrepaintState = ();
        fn id(&self) -> Option<ElementId> {
            None
        }
        fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
            None
        }
        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            (self.0.request_layout(window, cx), ())
        }
        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.0.prepaint(window, cx);
        }
        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            bounds: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            window.paint_layer(bounds, |window| self.0.paint(window, cx));
        }
    }

    impl Render for Probe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.frames.borrow_mut().push(Instant::now());
            if self.animate.get() {
                self.n2_left = N2_LEFT + (self.frames.borrow().len() % 40) as f32;
                window.request_animation_frame();
            } else if self.extra_frames > 0 {
                self.extra_frames -= 1;
                window.request_animation_frame();
            }
            let shown =
                |index: usize, view: &Option<NativeView>| view.clone().filter(|_| self.show[index]);
            let n2 = {
                let n2 = div()
                    .absolute()
                    .left(px(self.n2_left))
                    .top(px(N2.0))
                    .w(px(N2.1))
                    .h(px(N2.2))
                    .when_some(shown(1, &self.n2), |d, v| d.child(v))
                    .child(bounds_recorder(self.bounds[1].clone()));
                if self.n2_captured {
                    // A captured layer renders into a texture of its own, so the
                    // view must not show inside it. The layer covers only the
                    // view's box: captures must fit within 1024x1024 device pixels.
                    painted()
                        .absolute()
                        .left(px(self.n2_left))
                        .top(px(N2.0))
                        .w(px(N2.1))
                        .h(px(N2.2))
                        .layer_effect(LayerEffect::opacity(0.9).expect("a valid opacity"))
                        .child(n2.left(px(0.)).top(px(0.)))
                        .into_any_element()
                } else {
                    n2.into_any_element()
                }
            };
            let (mut n2_back, mut n2_front) = (None, None);
            if self.n2_in_front {
                n2_front = Some(n2);
            } else {
                n2_back = Some(n2);
            }
            let mouse_log = self.log.clone();
            let input_log = self.log.clone();
            let box_focus = self.box_focus.clone();
            let n4_second = shown(3, &self.n4).filter(|_| self.n4_twice);
            div()
                .key_context(CONTEXT)
                .size_full()
                .bg(rgb(ROOT_BG))
                .cursor_crosshair()
                .on_action(
                    cx.listener(|this, _: &Reserved, _, _| this.log.borrow_mut().reserved += 1),
                )
                .on_action(
                    cx.listener(|this, _: &Ordinary, _, _| this.log.borrow_mut().ordinary += 1),
                )
                .on_action(cx.listener(|this, _: &Chord, _, _| this.log.borrow_mut().chord += 1))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    this.log
                        .borrow_mut()
                        .root_keys
                        .push(event.keystroke.key.clone());
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &NextField, window, cx| {
                    this.log.borrow_mut().next += 1;
                    window.focus(&this.box_focus, cx);
                }))
                .on_action(cx.listener(|this, _: &PreviousField, window, cx| {
                    this.log.borrow_mut().previous += 1;
                    if let Some(n1) = &this.n1 {
                        window.focus(&n1.focus_handle(cx), cx);
                    }
                }))
                .child(rect_div(TWICE_RECT).bg(rgb(TWICE_BG)))
                .children(n2_back)
                .child(
                    div()
                        .id("scroll")
                        .absolute()
                        .left(px(SCROLL.0))
                        .top(px(SCROLL.1))
                        .w(relative(0.5))
                        .h(px(SCROLL.2))
                        .rounded(px(12.))
                        .bg(rgb(SCROLL_BG))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(div().flex_shrink_0().h(px(SPACER)))
                        .child(
                            div()
                                .relative()
                                .flex_shrink_0()
                                .w_full()
                                .h(px(N1_HEIGHT))
                                .bg(rgb(UNDER_VIEW))
                                .when_some(shown(0, &self.n1), |d, v| d.child(v))
                                .child(bounds_recorder(self.bounds[0].clone())),
                        )
                        .child(div().flex_shrink_0().h(px(600.))),
                )
                .children(n2_front)
                .child(InLayer(
                    rect_div(LAYER_RECT)
                        // Painted in the layer before N4: must never show.
                        .bg(rgb(UNDER_VIEW))
                        .child(
                            rect_div((
                                N4_RECT.0 - LAYER_RECT.0,
                                N4_RECT.1 - LAYER_RECT.1,
                                N4_RECT.2,
                                N4_RECT.3,
                            ))
                            .when_some(shown(3, &self.n4), |d, v| d.child(v))
                            .child(bounds_recorder(self.bounds[3].clone())),
                        )
                        .child(
                            rect_div((
                                LAYER_QUAD_RECT.0 - LAYER_RECT.0,
                                LAYER_QUAD_RECT.1 - LAYER_RECT.1,
                                LAYER_QUAD_RECT.2,
                                LAYER_QUAD_RECT.3,
                            ))
                            .bg(rgb(LAYER_QUAD)),
                        )
                        .into_any_element(),
                ))
                .child(rect_div(AFTER_LAYER_RECT).bg(rgb(AFTER_LAYER)))
                .when_some(n4_second, |d, v| d.child(rect_div(TWICE_RECT).child(v)))
                .child(
                    rect_div(N3_RECT)
                        .when_some(shown(2, &self.n3), |d, v| d.child(v))
                        .child(bounds_recorder(self.bounds[2].clone())),
                )
                .child(
                    // A hover-only hitbox, as a scrollbar has: must not block.
                    rect_div(HOVER_ONLY_RECT)
                        .id("hover-only")
                        .on_hover(|_, _, _| {}),
                )
                .child(
                    // Not occluding, but keeps its press by stopping propagation.
                    rect_div(KEEPER_RECT).id("keeper").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.log.borrow_mut().keeper_presses += 1;
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    rect_div((COVER_RECT.0, COVER_RECT.1, COVER_RECT.2, COVER_RECT.2))
                        .id("cover")
                        .bg(rgb(COVER))
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| this.log.borrow_mut().cover_presses += 1),
                        ),
                )
                .child(
                    rect_div(BOX_RECT)
                        .id("gpui-box")
                        .bg(rgb(BOX_BG))
                        .track_focus(&self.box_focus)
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                            this.log
                                .borrow_mut()
                                .gpui_keys
                                .push(event.keystroke.key.clone())
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.log.borrow_mut().box_presses += 1;
                                window.focus(&this.box_focus, cx);
                            }),
                        )
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |_, _, window, cx| {
                                    window.handle_input(
                                        &box_focus,
                                        ProbeInput(input_log.clone()),
                                        cx,
                                    )
                                },
                            )
                            .size_full(),
                        ),
                )
                .child(
                    // Every mouse event GPUI is told of, wherever it lands.
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let log = mouse_log.clone();
                            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, _| {
                                if phase == DispatchPhase::Bubble {
                                    log.borrow_mut()
                                        .gpui_mouse
                                        .push(format!("down {:?}", e.button));
                                }
                            });
                            let log = mouse_log.clone();
                            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
                                if phase == DispatchPhase::Bubble {
                                    log.borrow_mut()
                                        .gpui_mouse
                                        .push(format!("up {:?}", e.button));
                                }
                            });
                            let log = mouse_log.clone();
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, _| {
                                if phase == DispatchPhase::Bubble && e.pressed_button.is_some() {
                                    log.borrow_mut().gpui_mouse.push("drag".into());
                                }
                            });
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
        }
    }

    /// A window that only shows a native view, for the closing checks.
    struct Closing {
        view: Option<NativeView>,
    }
    impl Render for Closing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p_4().bg(rgb(ROOT_BG)).child(
                div()
                    .w(px(160.))
                    .h(px(30.))
                    .when_some(self.view.clone(), |d, v| d.child(v)),
            )
        }
    }

    /// GPUI's input handler for the box: records a composition and its end.
    struct ProbeInput(Rc<RefCell<Log>>);
    impl InputHandler for ProbeInput {
        fn selected_text_range(
            &mut self,
            _: bool,
            _: &mut Window,
            _: &mut App,
        ) -> Option<UTF16Selection> {
            Some(UTF16Selection {
                range: 0..0,
                reversed: false,
            })
        }
        fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
            self.0
                .borrow()
                .marked
                .as_ref()
                .map(|text| 0..text.encode_utf16().count())
        }
        fn text_for_range(
            &mut self,
            _: Range<usize>,
            _: &mut Option<Range<usize>>,
            _: &mut Window,
            _: &mut App,
        ) -> Option<String> {
            None
        }
        fn replace_text_in_range(
            &mut self,
            _: Option<Range<usize>>,
            _: &str,
            _: &mut Window,
            _: &mut App,
        ) {
            self.0.borrow_mut().marked = None;
        }
        fn replace_and_mark_text_in_range(
            &mut self,
            _: Option<Range<usize>>,
            text: &str,
            _: Option<Range<usize>>,
            _: &mut Window,
            _: &mut App,
        ) {
            self.0.borrow_mut().marked = Some(text.to_string());
        }
        fn unmark_text(&mut self, _: &mut Window, _: &mut App) {
            let mut log = self.0.borrow_mut();
            log.marked = None;
            log.unmarks += 1;
        }
        fn bounds_for_range(
            &mut self,
            _: Range<usize>,
            _: &mut Window,
            _: &mut App,
        ) -> Option<Bounds<Pixels>> {
            None
        }
        fn character_index_for_point(
            &mut self,
            _: Point<Pixels>,
            _: &mut Window,
            _: &mut App,
        ) -> Option<usize> {
            None
        }
    }

    fn pass(summary: &[String]) -> ! {
        println!("macOS native views probe passed: {}", summary.join("; "));
        std::process::exit(0);
    }
    fn fail(error: String) -> ! {
        eprintln!("macOS native views probe failed: {error}");
        std::process::exit(1);
    }
    fn inconclusive(reason: String) -> ! {
        eprintln!("macOS native views probe inconclusive: {reason}");
        std::process::exit(2);
    }

    // ---- AppKit and Core Graphics helpers ---------------------------------

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CgPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CgPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CgSize {
        width: f64,
        height: f64,
    }
    unsafe impl Encode for CgSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CgRect {
        origin: CgPoint,
        size: CgSize,
    }
    unsafe impl Encode for CgRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[CgPoint::ENCODING, CgSize::ENCODING]);
    }
    fn cg_rect(x: f64, y: f64, width: f64, height: f64) -> CgRect {
        CgRect {
            origin: CgPoint { x, y },
            size: CgSize { width, height },
        }
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NsRange {
        location: usize,
        length: usize,
    }
    unsafe impl Encode for NsRange {
        const ENCODING: Encoding =
            Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCreateImage(
            screen_bounds: CgRect,
            list_option: u32,
            window_id: u32,
            image_option: u32,
        ) -> *mut c_void;
        fn CGImageGetWidth(image: *mut c_void) -> usize;
        fn CGImageGetHeight(image: *mut c_void) -> usize;
        fn CGImageRelease(image: *mut c_void);
        fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextDrawImage(context: *mut c_void, rect: CgRect, image: *mut c_void);
        fn CGContextRelease(context: *mut c_void);
        fn CGWarpMouseCursorPosition(point: CgPoint) -> i32;
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
        static kCGColorSpaceSRGB: *const c_void;
    }

    /// Addresses of the window's AppKit objects (they outlive the probe).
    #[derive(Clone, Copy)]
    struct Ns {
        window: usize,
        gpui_view: usize,
        content_view: usize,
    }
    fn obj(address: usize) -> *mut AnyObject {
        address as *mut AnyObject
    }

    fn ns_objects(window: &Window) -> Ns {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)
            .expect("window handle")
            .as_raw()
        else {
            panic!("not an AppKit window");
        };
        let gpui_view = handle.ns_view.as_ptr() as *mut AnyObject;
        unsafe {
            let ns_window: *mut AnyObject = msg_send![gpui_view, window];
            let content_view: *mut AnyObject = msg_send![ns_window, contentView];
            Ns {
                window: ns_window as usize,
                gpui_view: gpui_view as usize,
                content_view: content_view as usize,
            }
        }
    }

    /// A rectangle in GPUI points from the top left of the content view.
    #[derive(Clone, Copy, Debug)]
    struct TopLeft {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }
    impl TopLeft {
        fn from_bounds(b: Bounds<Pixels>) -> Self {
            Self {
                x: f64::from(f32::from(b.origin.x)),
                y: f64::from(f32::from(b.origin.y)),
                w: f64::from(f32::from(b.size.width)),
                h: f64::from(f32::from(b.size.height)),
            }
        }
        fn intersect(self, other: Self) -> Option<Self> {
            let x0 = self.x.max(other.x);
            let y0 = self.y.max(other.y);
            let x1 = (self.x + self.w).min(other.x + other.w);
            let y1 = (self.y + self.h).min(other.y + other.h);
            (x1 > x0 && y1 > y0).then_some(Self {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })
        }
        /// Equal within `tolerance` points on every edge (bounds are snapped
        /// to device pixels).
        fn close_to(self, other: Self, tolerance: f64) -> bool {
            (self.x - other.x).abs() <= tolerance
                && (self.y - other.y).abs() <= tolerance
                && (self.w - other.w).abs() <= tolerance
                && (self.h - other.h).abs() <= tolerance
        }
    }

    /// A view's frame in the content view, flipped to GPUI's top-left origin.
    fn frame_in_content(ns: Ns, view: *mut AnyObject) -> TopLeft {
        unsafe {
            let bounds: CgRect = msg_send![view, bounds];
            let rect: CgRect = msg_send![view, convertRect: bounds, toView: obj(ns.content_view)];
            let content: CgRect = msg_send![obj(ns.content_view), bounds];
            let flipped: Bool = msg_send![obj(ns.content_view), isFlipped];
            let y = if flipped.as_bool() {
                rect.origin.y
            } else {
                content.size.height - rect.origin.y - rect.size.height
            };
            TopLeft {
                x: rect.origin.x,
                y,
                w: rect.size.width,
                h: rect.size.height,
            }
        }
    }

    fn superview(view: *mut AnyObject) -> *mut AnyObject {
        if view.is_null() {
            return ptr::null_mut();
        }
        unsafe { msg_send![view, superview] }
    }
    fn is_hidden(view: *mut AnyObject) -> bool {
        let hidden: Bool = unsafe { msg_send![view, isHidden] };
        hidden.as_bool()
    }
    fn is_descendant(view: *mut AnyObject, of: *mut AnyObject) -> bool {
        if view.is_null() || of.is_null() {
            return false;
        }
        let is_view: Bool = unsafe { msg_send![view, isKindOfClass: class!(NSView)] };
        if !is_view.as_bool() {
            return false;
        }
        let inside: Bool = unsafe { msg_send![view, isDescendantOf: of] };
        inside.as_bool()
    }
    /// Index of `view` among the content view's subviews (back to front).
    fn subview_index(ns: Ns, view: *mut AnyObject) -> Option<usize> {
        unsafe {
            let subviews: *mut AnyObject = msg_send![obj(ns.content_view), subviews];
            let count: usize = msg_send![subviews, count];
            (0..count).find(|&i| {
                let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: i];
                subview == view
            })
        }
    }
    fn container_count(ns: Ns) -> usize {
        let Some(class) = AnyClass::get(CONTAINER_CLASS) else {
            return 0;
        };
        unsafe {
            let subviews: *mut AnyObject = msg_send![obj(ns.content_view), subviews];
            let count: usize = msg_send![subviews, count];
            (0..count)
                .filter(|&i| {
                    let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: i];
                    let is: Bool = msg_send![subview, isKindOfClass: class];
                    is.as_bool()
                })
                .count()
        }
    }
    fn first_responder(ns: Ns) -> *mut AnyObject {
        unsafe { msg_send![obj(ns.window), firstResponder] }
    }
    /// A GPUI point in the window's coordinates.
    fn to_window(ns: Ns, x: f64, y: f64) -> CgPoint {
        unsafe {
            let content: CgRect = msg_send![obj(ns.content_view), bounds];
            msg_send![
                obj(ns.content_view),
                convertPoint: CgPoint { x, y: content.size.height - y },
                toView: ptr::null_mut::<AnyObject>()
            ]
        }
    }
    /// `[contentView hitTest:]` at a GPUI point.
    fn hit_test(ns: Ns, x: f64, y: f64) -> *mut AnyObject {
        // `hitTest:` takes the point in the superview's coordinates, which for
        // the content view are the window's.
        let point = to_window(ns, x, y);
        unsafe { msg_send![obj(ns.content_view), hitTest: point] }
    }
    fn field_text(field: &AnyObject) -> String {
        unsafe {
            let text: Retained<NSString> = msg_send![field, stringValue];
            text.to_string()
        }
    }
    fn is_key_window(ns: Ns) -> bool {
        let key: Bool = unsafe { msg_send![obj(ns.window), isKeyWindow] };
        key.as_bool()
    }
    fn make_key_and_order_front(ns: Ns) {
        unsafe {
            let _: () =
                msg_send![obj(ns.window), makeKeyAndOrderFront: ptr::null_mut::<AnyObject>()];
        }
    }
    /// Whether the GPUI view's Metal layer is opaque.
    fn layer_is_opaque(ns: Ns) -> bool {
        unsafe {
            let layer: *mut AnyObject = msg_send![obj(ns.gpui_view), layer];
            let opaque: Bool = msg_send![layer, isOpaque];
            opaque.as_bool()
        }
    }
    /// The window's background color as sRGB bytes and alpha.
    fn window_background(ns: Ns) -> ([u8; 3], f64) {
        unsafe {
            let color: *mut AnyObject = msg_send![obj(ns.window), backgroundColor];
            let srgb: *mut AnyObject = msg_send![class!(NSColorSpace), sRGBColorSpace];
            let color: *mut AnyObject = msg_send![color, colorUsingColorSpace: srgb];
            let r: f64 = msg_send![color, redComponent];
            let g: f64 = msg_send![color, greenComponent];
            let b: f64 = msg_send![color, blueComponent];
            let a: f64 = msg_send![color, alphaComponent];
            (
                [
                    (r * 255.).round() as u8,
                    (g * 255.).round() as u8,
                    (b * 255.).round() as u8,
                ],
                a,
            )
        }
    }
    /// The height of the primary screen, which Core Graphics measures from.
    fn primary_screen_height() -> f64 {
        unsafe {
            let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
            let primary: *mut AnyObject = msg_send![screens, firstObject];
            let frame: CgRect = msg_send![primary, frame];
            frame.size.height
        }
    }

    /// The window's content as composited by the window server, in sRGB.
    struct Screenshot {
        pixels: Vec<u8>,
        width: usize,
        height: usize,
        /// Pixels per GPUI point.
        scale: f64,
    }
    impl Screenshot {
        fn at(&self, x: f32, y: f32) -> [u8; 3] {
            let px = ((f64::from(x) * self.scale) as usize).min(self.width - 1);
            let py = ((f64::from(y) * self.scale) as usize).min(self.height - 1);
            let i = (py * self.width + px) * 4;
            [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
        }
    }
    /// Captures the window's content view through the window server. `None`
    /// if the window server gives no image (for example without Screen
    /// Recording permission on a system that requires it).
    fn capture(ns: Ns) -> Option<Screenshot> {
        unsafe {
            let window_number: isize = msg_send![obj(ns.window), windowNumber];
            let bounds: CgRect = msg_send![obj(ns.content_view), bounds];
            let in_window: CgRect = msg_send![
                obj(ns.content_view),
                convertRect: bounds,
                toView: ptr::null_mut::<AnyObject>()
            ];
            let on_screen: CgRect = msg_send![obj(ns.window), convertRectToScreen: in_window];
            // Core Graphics measures from the top left of the primary screen.
            let region = cg_rect(
                on_screen.origin.x,
                primary_screen_height() - on_screen.origin.y - on_screen.size.height,
                on_screen.size.width,
                on_screen.size.height,
            );
            // kCGWindowListOptionIncludingWindow; kCGWindowImageBoundsIgnoreFraming
            // | kCGWindowImageBestResolution.
            let image = CGWindowListCreateImage(region, 1 << 3, window_number as u32, 1 | (1 << 3));
            if image.is_null() {
                return None;
            }
            let (width, height) = (CGImageGetWidth(image), CGImageGetHeight(image));
            if width == 0 || height == 0 {
                CGImageRelease(image);
                return None;
            }
            let mut pixels = vec![0u8; width * height * 4];
            let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            // kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big: RGBA bytes.
            let context = CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                space,
                1 | (4 << 12),
            );
            if !context.is_null() {
                CGContextDrawImage(context, cg_rect(0., 0., width as f64, height as f64), image);
                CGContextRelease(context);
            }
            CGColorSpaceRelease(space);
            CGImageRelease(image);
            if context.is_null() {
                return None;
            }
            Some(Screenshot {
                pixels,
                width,
                height,
                scale: width as f64 / on_screen.size.width,
            })
        }
    }

    /// The pointer's position in Core Graphics' global coordinates.
    fn pointer_location() -> CgPoint {
        unsafe {
            let location: CgPoint = msg_send![class!(NSEvent), mouseLocation];
            CgPoint {
                x: location.x,
                y: primary_screen_height() - location.y,
            }
        }
    }
    /// Moves the real pointer to a GPUI point in the window.
    fn warp_pointer(ns: Ns, x: f64, y: f64) {
        unsafe {
            let in_window = to_window(ns, x, y);
            let on_screen: CgRect = msg_send![
                obj(ns.window),
                convertRectToScreen: cg_rect(in_window.x, in_window.y, 0., 0.)
            ];
            CGWarpMouseCursorPosition(CgPoint {
                x: on_screen.origin.x,
                y: primary_screen_height() - on_screen.origin.y,
            });
        }
    }
    fn current_cursor() -> *mut AnyObject {
        unsafe { msg_send![class!(NSCursor), currentCursor] }
    }
    fn same_cursor(a: *mut AnyObject, b: *mut AnyObject) -> bool {
        if a.is_null() || b.is_null() {
            return a == b;
        }
        let equal: Bool = unsafe { msg_send![a, isEqual: b] };
        a == b || equal.as_bool()
    }

    const SHIFT: usize = 1 << 17;
    const CONTROL: usize = 1 << 18;
    const COMMAND: usize = 1 << 20;
    const FUNCTION: usize = 1 << 23;

    /// Posts a real key down and key up to AppKit's queue (see macos_frames).
    fn post_key(ns: Ns, characters: &str, ignoring: &str, key_code: u16, flags: usize) {
        unsafe {
            let window_number: isize = msg_send![obj(ns.window), windowNumber];
            let process_info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            let characters = NSString::from_str(characters);
            let ignoring = NSString::from_str(ignoring);
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            for event_type in [10usize, 11usize] {
                let timestamp: f64 = msg_send![process_info, systemUptime];
                let event: *mut AnyObject = msg_send![
                    class!(NSEvent),
                    keyEventWithType: event_type,
                    location: CgPoint { x: 0., y: 0. },
                    modifierFlags: flags,
                    timestamp: timestamp,
                    windowNumber: window_number,
                    context: ptr::null_mut::<AnyObject>(),
                    characters: &*characters,
                    charactersIgnoringModifiers: &*ignoring,
                    isARepeat: Bool::NO,
                    keyCode: key_code
                ];
                assert!(!event.is_null(), "NSEvent keyEventWithType returned nil");
                let _: () = msg_send![app, postEvent: event, atStart: Bool::NO];
            }
        }
    }
    // NSEventType values.
    const LEFT_DOWN: usize = 1;
    const LEFT_UP: usize = 2;
    const RIGHT_DOWN: usize = 3;
    const RIGHT_UP: usize = 4;
    const MOVED: usize = 5;
    const LEFT_DRAGGED: usize = 6;
    /// Posts a real mouse event at a GPUI point.
    fn post_mouse(ns: Ns, event_type: usize, x: f64, y: f64) {
        unsafe {
            let window_number: isize = msg_send![obj(ns.window), windowNumber];
            let process_info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            let location = to_window(ns, x, y);
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let timestamp: f64 = msg_send![process_info, systemUptime];
            let click_count: isize = if event_type == MOVED { 0 } else { 1 };
            let event: *mut AnyObject = msg_send![
                class!(NSEvent),
                mouseEventWithType: event_type,
                location: location,
                modifierFlags: 0usize,
                timestamp: timestamp,
                windowNumber: window_number,
                context: ptr::null_mut::<AnyObject>(),
                eventNumber: 0isize,
                clickCount: click_count,
                pressure: if event_type == MOVED { 0.0f32 } else { 1.0f32 }
            ];
            assert!(!event.is_null(), "NSEvent mouseEventWithType returned nil");
            // `mouseEventWithType` leaves `buttonNumber` at 0 whatever the type,
            // so GPUI would read a right click as a left one. Real right clicks
            // carry button 1: set it through the event's `CGEvent`.
            let event = if matches!(event_type, RIGHT_DOWN | RIGHT_UP) {
                /// `kCGMouseEventButtonNumber`.
                const MOUSE_EVENT_BUTTON_NUMBER: u32 = 3;
                /// `CGEventRef`, typed so objc2's debug checks accept it.
                #[repr(C)]
                struct CgEvent {
                    _opaque: [u8; 0],
                }
                // SAFETY: `CGEventRef` is a pointer to the opaque `__CGEvent`.
                unsafe impl objc2::encode::RefEncode for CgEvent {
                    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(
                        &objc2::encode::Encoding::Struct("__CGEvent", &[]),
                    );
                }
                let cg_event: *mut CgEvent = msg_send![event, CGEvent];
                assert!(!cg_event.is_null(), "a mouse NSEvent had no CGEvent");
                CGEventSetIntegerValueField(cg_event.cast(), MOUSE_EVENT_BUTTON_NUMBER, 1);
                let right: *mut AnyObject = msg_send![class!(NSEvent), eventWithCGEvent: cg_event];
                assert!(!right.is_null(), "NSEvent eventWithCGEvent returned nil");
                right
            } else {
                event
            };
            let _: () = msg_send![app, postEvent: event, atStart: Bool::NO];
        }
    }
    fn post_click(ns: Ns, x: f64, y: f64) {
        post_mouse(ns, LEFT_DOWN, x, y);
        post_mouse(ns, LEFT_UP, x, y);
    }
    /// Starts a composition in GPUI's own view, as an input method would.
    fn set_marked_text(ns: Ns, text: &str) {
        unsafe {
            let text = NSString::from_str(text);
            let _: () = msg_send![
                obj(ns.gpui_view),
                setMarkedText: &*text,
                selectedRange: NsRange { location: 1, length: 0 },
                replacementRange: NsRange { location: usize::MAX >> 1, length: 0 } // NSNotFound
            ];
        }
    }

    fn srgb(hex: u32) -> Retained<AnyObject> {
        let [r, g, b] = rgb_of(hex).map(|c| f64::from(c) / 255.);
        unsafe {
            msg_send![
                class!(NSColor),
                colorWithSRGBRed: r,
                green: g,
                blue: b,
                alpha: 1.0f64
            ]
        }
    }
    /// An editable text field that fills itself with `N1_COLOR`.
    fn new_text_field() -> Retained<AnyObject> {
        unsafe {
            let field: Retained<AnyObject> =
                msg_send![class!(NSTextField), textFieldWithString: &*NSString::from_str("")];
            let _: () = msg_send![&*field, setBezeled: Bool::NO];
            let _: () = msg_send![&*field, setBordered: Bool::NO];
            let _: () = msg_send![&*field, setDrawsBackground: Bool::YES];
            let _: () = msg_send![&*field, setBackgroundColor: &*srgb(N1_COLOR)];
            let _: () = msg_send![&*field, setFocusRingType: 1usize]; // NSFocusRingTypeNone
            field
        }
    }
    /// A solid `NSBox`, which doesn't accept first responder.
    fn new_box(color: u32) -> Retained<AnyObject> {
        unsafe {
            let view: Allocated<AnyObject> = msg_send![class!(NSBox), alloc];
            let view: Retained<AnyObject> =
                msg_send![view, initWithFrame: cg_rect(0., 0., 10., 10.)];
            let _: () = msg_send![&*view, setBoxType: 4usize]; // NSBoxCustom
            let _: () = msg_send![&*view, setTitlePosition: 0usize]; // NSNoTitle
            let _: () = msg_send![&*view, setBorderWidth: 0.0f64];
            let _: () = msg_send![&*view, setFillColor: &*srgb(color)];
            view
        }
    }
    thread_local! {
        /// What the probe view was given: "key:q" (used), "passed:w" (passed
        /// up), "equivalent:j", and mouse events ("mouse down", "right up").
        static PROBE_VIEW_SAW: RefCell<Vec<String>> = RefCell::default();
    }
    fn probe_view_saw(entry: &str) -> bool {
        PROBE_VIEW_SAW.with(|saw| saw.borrow().iter().any(|e| e == entry))
    }
    fn probe_view_saw_key(key: &str) -> bool {
        PROBE_VIEW_SAW.with(|saw| {
            saw.borrow().iter().any(|e| {
                e.split_once(':')
                    .is_some_and(|(kind, k)| k == key && kind != "mouse")
            })
        })
    }
    fn probe_view_mouse_count() -> usize {
        PROBE_VIEW_SAW.with(|saw| {
            saw.borrow()
                .iter()
                .filter(|e| e.starts_with("mouse") || e.starts_with("right"))
                .count()
        })
    }
    /// # Safety
    ///
    /// `event` must be a live key `NSEvent`.
    unsafe fn event_key(event: *mut AnyObject) -> String {
        let key: Retained<NSString> = unsafe { msg_send![event, charactersIgnoringModifiers] };
        key.to_string()
    }
    fn note(entry: String) {
        PROBE_VIEW_SAW.with(|saw| saw.borrow_mut().push(entry));
    }
    /// See `PROBE_VIEW_SAW` and the module docs (N3).
    fn probe_view_class() -> &'static AnyClass {
        static CLASS: std::sync::OnceLock<&'static AnyClass> = std::sync::OnceLock::new();
        CLASS.get_or_init(|| {
            extern "C" fn yes(_: &AnyObject, _: Sel) -> Bool {
                Bool::YES
            }
            extern "C" fn accepts_first_mouse(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
                Bool::YES
            }
            extern "C" fn draw_rect(this: &AnyObject, _: Sel, _: CgRect) {
                unsafe {
                    let _: () = msg_send![&*srgb(N3_COLOR), setFill];
                    let bounds: CgRect = msg_send![this, bounds];
                    let _: () = msg_send![class!(NSBezierPath), fillRect: bounds];
                }
            }
            extern "C" fn reset_cursor_rects(this: &AnyObject, _: Sel) {
                unsafe {
                    let bounds: CgRect = msg_send![this, bounds];
                    let cursor: *mut AnyObject = msg_send![class!(NSCursor), openHandCursor];
                    let _: () = msg_send![this, addCursorRect: bounds, cursor: cursor];
                }
            }
            extern "C" fn mouse_down(_: &AnyObject, _: Sel, _: *mut AnyObject) {
                note("mouse down".into());
            }
            extern "C" fn mouse_dragged(_: &AnyObject, _: Sel, _: *mut AnyObject) {
                note("mouse dragged".into());
            }
            extern "C" fn mouse_up(_: &AnyObject, _: Sel, _: *mut AnyObject) {
                note("mouse up".into());
            }
            extern "C" fn right_mouse_down(_: &AnyObject, _: Sel, _: *mut AnyObject) {
                note("right down".into());
            }
            extern "C" fn right_mouse_up(_: &AnyObject, _: Sel, _: *mut AnyObject) {
                note("right up".into());
            }
            extern "C" fn key_down(this: &AnyObject, _: Sel, event: *mut AnyObject) {
                // SAFETY: AppKit passes a live key event, on the main thread.
                let key = unsafe { event_key(event) };
                if key == "q" {
                    note(format!("key:{key}"));
                } else {
                    note(format!("passed:{key}"));
                    // NSResponder passes the key to the next responder.
                    unsafe {
                        let _: () = msg_send![super(this, class!(NSView)), keyDown: event];
                    }
                }
            }
            extern "C" fn perform_key_equivalent(
                this: &AnyObject,
                _: Sel,
                event: *mut AnyObject,
            ) -> Bool {
                // SAFETY: AppKit passes a live key event, on the main thread.
                let key = unsafe { event_key(event) };
                note(format!("equivalent:{key}"));
                if key == "j" {
                    Bool::YES
                } else {
                    unsafe { msg_send![super(this, class!(NSView)), performKeyEquivalent: event] }
                }
            }
            let mut builder = ClassBuilder::new(c"NativeViewsProbeView", class!(NSView))
                .expect("the probe registers its view class once");
            // SAFETY: Each function matches its selector's signature.
            unsafe {
                builder.add_method(sel!(acceptsFirstResponder), yes as extern "C" fn(_, _) -> _);
                builder.add_method(sel!(isOpaque), yes as extern "C" fn(_, _) -> _);
                builder.add_method(
                    sel!(acceptsFirstMouse:),
                    accepts_first_mouse as extern "C" fn(_, _, _) -> _,
                );
                builder.add_method(sel!(drawRect:), draw_rect as extern "C" fn(_, _, _));
                builder.add_method(
                    sel!(resetCursorRects),
                    reset_cursor_rects as extern "C" fn(_, _),
                );
                builder.add_method(sel!(mouseDown:), mouse_down as extern "C" fn(_, _, _));
                builder.add_method(sel!(mouseDragged:), mouse_dragged as extern "C" fn(_, _, _));
                builder.add_method(sel!(mouseUp:), mouse_up as extern "C" fn(_, _, _));
                builder.add_method(
                    sel!(rightMouseDown:),
                    right_mouse_down as extern "C" fn(_, _, _),
                );
                builder.add_method(
                    sel!(rightMouseUp:),
                    right_mouse_up as extern "C" fn(_, _, _),
                );
                builder.add_method(sel!(keyDown:), key_down as extern "C" fn(_, _, _));
                builder.add_method(
                    sel!(performKeyEquivalent:),
                    perform_key_equivalent as extern "C" fn(_, _, _) -> _,
                );
            }
            builder.register()
        })
    }
    fn new_probe_view() -> Retained<AnyObject> {
        unsafe {
            let view: Allocated<AnyObject> = msg_send![probe_view_class(), alloc];
            msg_send![view, initWithFrame: cg_rect(0., 0., 10., 10.)]
        }
    }
    fn attach(view: &AnyObject, window: &mut Window, cx: &mut App) -> anyhow::Result<NativeView> {
        // SAFETY: Every view the probe attaches is a new `NSView` in no view
        // hierarchy, and windows are used on the main thread.
        unsafe { NativeView::new(NonNull::from(view).cast::<c_void>(), window, cx) }
    }

    fn rgb_of(hex: u32) -> [u8; 3] {
        [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
    }
    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= TOLERANCE)
    }

    gpui_platform::application().run(move |cx| {
        cx.bind_keys([
            KeyBinding::new("cmd-k", Reserved, Some(CONTEXT)),
            KeyBinding::new("f3", Ordinary, Some(CONTEXT)),
            // The probe view performs cmd-J itself and leaves cmd-L.
            KeyBinding::new("cmd-j", Ordinary, Some(CONTEXT)),
            KeyBinding::new("cmd-l", Ordinary, Some(CONTEXT)),
            KeyBinding::new("ctrl-g ctrl-h", Chord, Some(CONTEXT)),
            KeyBinding::new("tab", NextField, Some(CONTEXT)),
            KeyBinding::new("shift-tab", PreviousField, Some(CONTEXT)),
        ]);
        let frames: Rc<RefCell<Vec<Instant>>> = Rc::default();
        let animate = Rc::new(Cell::new(false));
        let log: Rc<RefCell<Log>> = Rc::default();
        let bounds: [BoundsCell; 4] = Default::default();
        let field = new_text_field();
        let solid_box = new_box(N2_COLOR);
        let probe_view = new_probe_view();
        let layer_box = new_box(N4_COLOR);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(80.), px(80.)),
                        size(px(WINDOW.0), px(WINDOW.1)),
                    ))),
                    inactive_frame_interval: None,
                    low_power_frame_interval: None,
                    thermal_frame_interval: None,
                    ..Default::default()
                },
                {
                    let (frames, animate, log, bounds) =
                        (frames.clone(), animate.clone(), log.clone(), bounds.clone());
                    let views = [&field, &solid_box, &probe_view, &layer_box].map(|v| v.clone());
                    move |window, cx| {
                        let [n1, n2, n3, n4] = ["NSTextField", "NSBox", "probe view", "layer NSBox"]
                            .into_iter()
                            .zip(views)
                            .map(|(name, view)| {
                                attach(&view, window, cx)
                                    .unwrap_or_else(|e| fail(format!("attaching the {name}: {e:#}")))
                            })
                            .collect::<Vec<_>>()
                            .try_into()
                            .unwrap_or_else(|_| unreachable!());
                        n1.reserve_action::<Reserved>();
                        n1.reserve_action::<NextField>();
                        n1.reserve_action::<PreviousField>();
                        n3.reserve_action::<Reserved>();
                        n3.reserve_action::<Chord>();
                        cx.new(|cx| {
                            let box_focus = cx.focus_handle();
                            box_focus.focus(window, cx);
                            Probe {
                                n1: Some(n1),
                                n2: Some(n2),
                                n3: Some(n3),
                                n4: Some(n4),
                                show: [true; 4],
                                n2_in_front: true,
                                n2_captured: false,
                                n4_twice: false,
                                n2_left: N2_LEFT,
                                extra_frames: 0,
                                scroll: ScrollHandle::new(),
                                bounds,
                                box_focus,
                                log,
                                frames,
                                animate,
                            }
                        })
                    }
                },
            )
            .expect("open real macOS window");
        cx.activate(true);

        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let sleep = move |ms| executor.timer(Duration::from_millis(ms));
            let mut summary: Vec<String> = Vec::new();
            let mut unverified: Vec<String> = Vec::new();
            let field_ptr = Retained::as_ptr(&field) as *mut AnyObject;
            let box_ptr = Retained::as_ptr(&solid_box) as *mut AnyObject;
            let probe_view_ptr = Retained::as_ptr(&probe_view) as *mut AnyObject;
            let layer_box_ptr = Retained::as_ptr(&layer_box) as *mut AnyObject;
            let view_ptrs = [field_ptr, box_ptr, probe_view_ptr, layer_box_ptr];
            let frame_count = || frames.borrow().len();
            let count_since = |since: Instant| frames.borrow().iter().filter(|t| **t >= since).count();

            // Takes the async context explicitly: macro hygiene would otherwise
            // resolve `cx` to the task's own context inside the closures below.
            macro_rules! update {
                ($async_cx:expr, |$probe:pat_param, $window:pat_param, $cx:pat_param| $body:expr) => {
                    window
                        .update($async_cx, |$probe, $window, $cx| $body)
                        .unwrap_or_else(|e| fail(format!("window gone: {e:#}")))
                };
            }
            /// Changes the probe view and waits for it to render two frames:
            /// AppKit layout follows a frame as it is drawn, so the first one
            /// is on screen and laid out by then.
            macro_rules! change {
                (|$probe:ident| $body:expr) => {{
                    let before = frame_count();
                    update!(cx, |$probe, _window, cx| {
                        let () = $body;
                        $probe.extra_frames = 1;
                        cx.notify();
                    });
                    let mut waited = 0;
                    while frame_count() < before + 2 {
                        if waited >= 1000 {
                            fail(format!("fewer than two frames within 1 s of a change at {}:{}", file!(), line!()));
                        }
                        sleep(5).await;
                        waited += 5;
                    }
                }};
            }
            /// Waits up to `ms` for a condition.
            macro_rules! wait_for {
                ($ms:expr, $cond:expr, $what:expr) => {{
                    let mut waited = 0;
                    while !$cond {
                        if waited >= $ms {
                            fail(format!("{} (waited {} ms)", $what, $ms));
                        }
                        sleep(10).await;
                        waited += 10;
                    }
                }};
            }
            /// Like `wait_for!`, but returns whether the condition held.
            macro_rules! poll_for {
                ($ms:expr, $cond:expr) => {{
                    let mut waited = 0;
                    let mut held = $cond;
                    while !held && waited < $ms {
                        sleep(10).await;
                        waited += 10;
                        held = $cond;
                    }
                    held
                }};
            }

            // 0. First frame, key and visible.
            wait_for!(15_000, frame_count() > 0, "the window never rendered a frame".to_string());
            let ns = update!(cx, |_p, window, _cx| ns_objects(window));
            make_key_and_order_front(ns);
            sleep(500).await;
            let visible = |cx: &mut AsyncApp| window.update(cx, |_, w, _| w.is_visible()).unwrap_or(false);
            if !visible(cx) || !is_key_window(ns) {
                inconclusive("the window could not be made key and visible".into());
            }

            // A window-server screenshot, after giving the window server a moment.
            macro_rules! screenshot {
                ($what:expr) => {{
                    sleep(150).await;
                    let shot = capture(ns);
                    if shot.is_none() {
                        let note = format!("{}: window-server capture unavailable (Screen Recording permission?)", $what);
                        if !unverified.contains(&note) {
                            unverified.push(note);
                        }
                    }
                    shot
                }};
            }
            let expect_px = |shot: &Screenshot, x: f32, y: f32, hex: u32, what: &str| {
                let p = shot.at(x, y);
                if near(p, rgb_of(UNDER_VIEW)) && hex != UNDER_VIEW {
                    fail(format!("pixel at ({x}, {y}) {what}: the red quad painted before a native view shows through"));
                }
                if !near(p, rgb_of(hex)) {
                    fail(format!("pixel at ({x}, {y}) {what}: {p:?}, expected #{hex:06x}"));
                }
            };

            // 1. Layout.
            let scroll_rect = |cx: &mut AsyncApp| {
                let width = update!(cx, |_p, window, _cx| f32::from(window.viewport_size().width)) * 0.5;
                TopLeft { x: SCROLL.0 as f64, y: SCROLL.1 as f64, w: width as f64, h: SCROLL.2 as f64 }
            };
            let check_frames = |label: &str, ns: Ns, cx: &mut AsyncApp| {
                let (shown, present) = update!(cx, |p, _w, _cx| (
                    p.show,
                    [p.n1.is_some(), p.n2.is_some() && !p.n2_captured, p.n3.is_some(), p.n4.is_some()]
                ));
                let clip = scroll_rect(cx);
                for (index, name) in ["N1", "N2", "N3", "N4"].into_iter().enumerate() {
                    if !present[index] {
                        continue;
                    }
                    let view = view_ptrs[index];
                    let container = superview(view);
                    if container.is_null() || superview(container) != obj(ns.content_view) {
                        fail(format!("{label}: {name} isn't in a container in the content view"));
                    }
                    if !shown[index] {
                        if !is_hidden(container) {
                            fail(format!("{label}: {name} isn't painted but its container is shown"));
                        }
                        continue;
                    }
                    let recorded = bounds[index].get().unwrap_or_else(|| fail(format!("{label}: {name} was never laid out")));
                    let expected = TopLeft::from_bounds(recorded);
                    let visible_part = if index == 0 { expected.intersect(clip) } else { Some(expected) };
                    match visible_part {
                        None => {
                            if !is_hidden(container) {
                                fail(format!("{label}: {name} is clipped away but its container is shown"));
                            }
                        }
                        Some(visible_part) => {
                            if is_hidden(container) {
                                fail(format!("{label}: {name} is painted but its container is hidden"));
                            }
                            let frame = frame_in_content(ns, view);
                            if !frame.close_to(expected, 1.0) {
                                fail(format!("{label}: {name} frame {frame:?} doesn't follow its element {expected:?} within two frames"));
                            }
                            let container_frame = frame_in_content(ns, container);
                            if !container_frame.close_to(visible_part, 1.0) {
                                fail(format!("{label}: {name} container {container_frame:?} isn't its element clipped to the content mask {visible_part:?}"));
                            }
                        }
                    }
                }
            };
            change!(|p| p.scroll.set_offset(point(px(0.), px(0.))));
            check_frames("initial layout", ns, cx);
            let order = |ns: Ns| {
                (
                    subview_index(ns, superview(field_ptr)),
                    subview_index(ns, superview(box_ptr)),
                    subview_index(ns, obj(ns.gpui_view)),
                )
            };
            match order(ns) {
                (Some(n1), Some(n2), Some(gpui)) if n1 < n2 && n2 < gpui => {}
                other => fail(format!("subview order (N1, N2, GPUI) {other:?}: expected N1 < N2 < GPUI, in paint order and below GPUI")),
            }
            for (index, view) in view_ptrs.into_iter().enumerate() {
                match (subview_index(ns, superview(view)), subview_index(ns, obj(ns.gpui_view))) {
                    (Some(view), Some(gpui)) if view < gpui => {}
                    other => fail(format!("N{} container must sit below GPUI's view: {other:?}", index + 1)),
                }
            }
            summary.push("frames and containers follow layout within two frames; stacked in paint order below GPUI".into());

            // 2. Compositing.
            if layer_is_opaque(ns) {
                fail("GPUI's layer is opaque while native views show".into());
            }
            let n1_top = SCROLL.1 + SPACER;
            // Points in GPUI pixels (f32) for pixels, and in points (f64) for AppKit.
            let n2_only: (f32, f32) = (400., N2.0 + 60.);
            let overlap: (f32, f32) = (330., N2.0 + 25.);
            let n3_uncovered: (f64, f64) = (380., 360.);
            if let Some(shot) = screenshot!("compositing") {
                expect_px(&shot, 100., n1_top + 50., N1_COLOR, "inside N1");
                expect_px(&shot, COVER_RECT.0 + 20., COVER_RECT.1 + 20., COVER, "GPUI quad painted after N1");
                expect_px(&shot, 20., 20., ROOT_BG, "outside every view");
                expect_px(&shot, 100., SCROLL.1 + 20., SCROLL_BG, "scroll view above N1");
                expect_px(&shot, n2_only.0, n2_only.1, N2_COLOR, "inside N2 only");
                expect_px(&shot, overlap.0, overlap.1, N2_COLOR, "N1 and N2 overlap (N2 painted later)");
                expect_px(&shot, 380., 360., N3_COLOR, "inside N3");
                expect_px(&shot, BOX_RECT.0 + 20., BOX_RECT.1 + 20., BOX_BG, "GPUI box");
                expect_px(&shot, N4_RECT.0 + 30., N4_RECT.1 + 30., N4_COLOR, "N4 inside a paint_layer");
                expect_px(&shot, LAYER_QUAD_RECT.0 + 20., LAYER_QUAD_RECT.1 + 50., LAYER_QUAD, "quad the layer paints beside N4");
                expect_px(&shot, AFTER_LAYER_RECT.0 + 10., AFTER_LAYER_RECT.1 + 10., AFTER_LAYER, "quad painted after N4's layer");
                summary.push("window server: views show where uncovered, earlier GPUI content never, later content covers them (also around a paint_layer); layer non-opaque".into());
            }

            // 3. Hit testing.
            let n1_point = (100.0f64, f64::from(n1_top + 50.));
            let hits = |ns: Ns| {
                [
                    ("N1 uncovered", is_descendant(hit_test(ns, n1_point.0, n1_point.1), field_ptr)),
                    ("cover over N1", hit_test(ns, f64::from(COVER_RECT.0 + 20.), f64::from(COVER_RECT.1 + 20.)) == obj(ns.gpui_view)),
                    ("GPUI box", hit_test(ns, f64::from(BOX_RECT.0 + 20.), f64::from(BOX_RECT.1 + 20.)) == obj(ns.gpui_view)),
                    ("N2 only", is_descendant(hit_test(ns, f64::from(n2_only.0), f64::from(n2_only.1)), box_ptr)),
                    ("N1/N2 overlap -> N2", is_descendant(hit_test(ns, f64::from(overlap.0), f64::from(overlap.1)), box_ptr)),
                    ("N3 uncovered", hit_test(ns, n3_uncovered.0, n3_uncovered.1) == probe_view_ptr),
                    ("hover-only over N3", hit_test(ns, f64::from(HOVER_ONLY_RECT.0 + 20.), f64::from(HOVER_ONLY_RECT.1 + 40.)) == probe_view_ptr),
                    ("N4 in a layer", is_descendant(hit_test(ns, f64::from(N4_RECT.0 + 30.), f64::from(N4_RECT.1 + 30.)), layer_box_ptr)),
                    ("layer quad", hit_test(ns, f64::from(LAYER_QUAD_RECT.0 + 20.), f64::from(LAYER_QUAD_RECT.1 + 50.)) == obj(ns.gpui_view)),
                ]
            };
            let wrong: Vec<_> = hits(ns).into_iter().filter(|(_, ok)| !ok).map(|(what, _)| what).collect();
            if !wrong.is_empty() {
                fail(format!("hitTest found the wrong view at: {wrong:?}"));
            }
            summary.push("hitTest: view where uncovered, GPUI over it, front view in overlap, hover-only doesn't block".into());

            // 4. Scrolling.
            change!(|p| p.scroll.set_offset(point(px(0.), px(-80.))));
            check_frames("scrolled 80", ns, cx);
            if let Some(shot) = screenshot!("scrolling") {
                expect_px(&shot, 100., SCROLL.1 - 10., ROOT_BG, "N1 clipped above the scroll view");
                expect_px(&shot, 100., SCROLL.1 + 20., N1_COLOR, "visible part of the scrolled N1");
            }
            change!(|p| p.scroll.set_offset(point(px(0.), px(-300.))));
            check_frames("scrolled out", ns, cx);
            if !is_hidden(superview(field_ptr)) {
                fail("a native view scrolled out of its clip must be hidden".into());
            }
            change!(|p| p.scroll.set_offset(point(px(0.), px(0.))));
            check_frames("scrolled back", ns, cx);
            summary.push("scroll: frame follows, clipped to the scroll view (square corners), hidden when out".into());

            // 5. Paint order swap.
            change!(|p| p.n2_in_front = false);
            match order(ns) {
                (Some(n1), Some(n2), Some(gpui)) if n2 < n1 && n1 < gpui => {}
                other => fail(format!("after painting N2 first, subview order (N1, N2, GPUI) {other:?}: expected N2 < N1 < GPUI")),
            }
            if !is_descendant(hit_test(ns, f64::from(overlap.0), f64::from(overlap.1)), field_ptr) {
                fail("after painting N2 first, the overlap must hit N1".into());
            }
            if let Some(shot) = screenshot!("paint order") {
                expect_px(&shot, overlap.0, overlap.1, N1_COLOR, "overlap with N1 painted later");
            }
            change!(|p| p.n2_in_front = true);
            summary.push("paint order swaps the subviews".into());

            // 6. Painted twice: only the first occurrence shows.
            let n4_frame = frame_in_content(ns, layer_box_ptr);
            change!(|p| p.n4_twice = true);
            check_frames("N4 painted twice", ns, cx);
            if !frame_in_content(ns, layer_box_ptr).close_to(n4_frame, 0.5) {
                fail("painting N4 a second time moved it".into());
            }
            if hit_test(ns, f64::from(TWICE_RECT.0 + 30.), f64::from(TWICE_RECT.1 + 20.)) != obj(ns.gpui_view) {
                fail("N4's second occurrence blocks the mouse".into());
            }
            if let Some(shot) = screenshot!("painted twice") {
                expect_px(&shot, TWICE_RECT.0 + 30., TWICE_RECT.1 + 20., TWICE_BG, "under N4's second occurrence");
            }
            change!(|p| p.n4_twice = false);
            summary.push("painted twice: only the first occurrence shows or takes the mouse".into());

            // 7. Inside a captured layer, the view is hidden and frames go on.
            let errors_before = CAPTURE.0.lock().unwrap().len();
            change!(|p| p.n2_captured = true);
            change!(|_p| ());
            if !is_hidden(superview(box_ptr)) {
                fail("a native view inside a captured layer must be hidden".into());
            }
            if hit_test(ns, f64::from(n2_only.0), f64::from(n2_only.1)) != obj(ns.gpui_view) {
                fail("a native view inside a captured layer still takes the mouse".into());
            }
            if let Some(shot) = screenshot!("captured layer")
                && near(shot.at(n2_only.0, n2_only.1), rgb_of(N2_COLOR))
            {
                fail("a native view inside a captured layer still shows".into());
            }
            if CAPTURE.0.lock().unwrap().len() != errors_before {
                fail(format!("errors logged with a native view inside a captured layer: {:?}", &CAPTURE.0.lock().unwrap()[errors_before..]));
            }
            change!(|p| p.n2_captured = false);
            check_frames("out of the captured layer", ns, cx);
            summary.push("inside a captured layer: hidden, no render errors, frames go on".into());

            // 8. Mouse.
            let focused = |index: usize, cx: &mut AsyncApp| {
                update!(cx, |p, window, cx| [&p.n1, &p.n2, &p.n3, &p.n4][index]
                    .as_ref()
                    .is_some_and(|v| v.focus_handle(cx).is_focused(window)))
            };
            let box_focused = |cx: &mut AsyncApp| update!(cx, |p, window, _cx| p.box_focus.is_focused(window));
            let gpui_mouse = |log: &Rc<RefCell<Log>>, since: usize| log.borrow().gpui_mouse[since..].to_vec();
            update!(cx, |p, window, cx| window.focus(&p.box_focus, cx));
            sleep(100).await;
            post_click(ns, n1_point.0, n1_point.1);
            wait_for!(1000, is_descendant(first_responder(ns), field_ptr) && focused(0, cx), "a click on the uncovered field didn't give it keyboard input and GPUI focus".to_string());
            let cover_before = log.borrow().cover_presses;
            post_click(ns, f64::from(COVER_RECT.0 + 20.), f64::from(COVER_RECT.1 + 20.));
            wait_for!(1000, log.borrow().cover_presses == cover_before + 1, "a click on the occluding GPUI quad over the field didn't reach it".to_string());
            post_click(ns, f64::from(BOX_RECT.0 + 20.), f64::from(BOX_RECT.1 + 20.));
            wait_for!(1000, box_focused(cx) && first_responder(ns) == obj(ns.gpui_view), "a click on GPUI content didn't take keyboard input back".to_string());
            // N3: the view gets the click and focus; GPUI is told of press and release.
            let since = log.borrow().gpui_mouse.len();
            post_click(ns, n3_uncovered.0, n3_uncovered.1);
            wait_for!(1000, probe_view_saw("mouse up") && first_responder(ns) == probe_view_ptr && focused(2, cx), "a click on the uncovered probe view didn't reach it and focus its handle".to_string());
            wait_for!(500, gpui_mouse(&log, since).contains(&"up Left".to_string()), format!("GPUI wasn't told of the release of a press in the view: {:?}", gpui_mouse(&log, since)));
            let since = log.borrow().gpui_mouse.len();
            post_mouse(ns, RIGHT_DOWN, n3_uncovered.0, n3_uncovered.1);
            post_mouse(ns, RIGHT_UP, n3_uncovered.0, n3_uncovered.1);
            wait_for!(1000, probe_view_saw("right up") && gpui_mouse(&log, since).contains(&"up Right".to_string()), format!("a right click on the view didn't reach it with GPUI told of its release: {:?}", gpui_mouse(&log, since)));
            // A hover-only element over the view doesn't keep the press.
            let view_mouse = probe_view_mouse_count();
            post_click(ns, f64::from(HOVER_ONLY_RECT.0 + 20.), f64::from(HOVER_ONLY_RECT.1 + 40.));
            wait_for!(1000, probe_view_mouse_count() >= view_mouse + 2, "a click on a hover-only element over the view didn't reach the view".to_string());
            // An element that stops propagation keeps the press, drag and release.
            let view_mouse = probe_view_mouse_count();
            let keeper_before = log.borrow().keeper_presses;
            let since = log.borrow().gpui_mouse.len();
            let keeper = (f64::from(KEEPER_RECT.0 + 20.), f64::from(KEEPER_RECT.1 + 20.));
            post_mouse(ns, LEFT_DOWN, keeper.0, keeper.1);
            post_mouse(ns, LEFT_DRAGGED, n3_uncovered.0, n3_uncovered.1);
            post_mouse(ns, LEFT_UP, n3_uncovered.0, n3_uncovered.1);
            wait_for!(1000, log.borrow().keeper_presses == keeper_before + 1 && gpui_mouse(&log, since).contains(&"up Left".to_string()), format!("the element that stops propagation didn't keep its press and release: {:?}", gpui_mouse(&log, since)));
            if !gpui_mouse(&log, since).contains(&"drag".to_string()) {
                fail(format!("GPUI didn't get the drag after a press it kept: {:?}", gpui_mouse(&log, since)));
            }
            sleep(100).await;
            if probe_view_mouse_count() != view_mouse {
                fail("the view saw part of a press that a GPUI element over it kept".into());
            }
            summary.push("mouse: uncovered clicks reach the view and focus its handle; occluding and propagation-stopping elements keep press, drag and release; hover-only doesn't block; GPUI gets each release".into());

            // 9. Cursor precedence: app system cursor > native view cursor > GPUI.
            let pointer = pointer_location();
            let cursor_at = |x: f64, y: f64| {
                warp_pointer(ns, x, y);
                post_mouse(ns, MOVED, x, y);
                unsafe {
                    let _: () = msg_send![obj(ns.window), invalidateCursorRectsForView: obj(ns.gpui_view)];
                    let _: () = msg_send![obj(ns.window), invalidateCursorRectsForView: probe_view_ptr];
                }
            };
            let crosshair: *mut AnyObject = unsafe { msg_send![class!(NSCursor), crosshairCursor] };
            let open_hand: *mut AnyObject = unsafe { msg_send![class!(NSCursor), openHandCursor] };
            let not_allowed: *mut AnyObject = unsafe { msg_send![class!(NSCursor), operationNotAllowedCursor] };
            cursor_at(20., 20.);
            if poll_for!(1000, same_cursor(current_cursor(), crosshair)) {
                cursor_at(n3_uncovered.0, n3_uncovered.1);
                if !poll_for!(1000, same_cursor(current_cursor(), open_hand)) {
                    fail("over an uncovered native view, the view's cursor must replace GPUI's".into());
                }
                update!(cx, |_p, window, _cx| MacSystemCursor::set_for_window(window, Some(MacSystemCursor::OperationNotAllowed)))
                    .unwrap_or_else(|e| fail(format!("setting a system cursor failed: {e:#}")));
                cursor_at(n3_uncovered.0 + 1., n3_uncovered.1);
                if !poll_for!(1000, same_cursor(current_cursor(), not_allowed)) {
                    fail("an app-set system cursor must win over a native view's cursor".into());
                }
                cursor_at(21., 20.);
                if !poll_for!(1000, same_cursor(current_cursor(), not_allowed)) {
                    fail("an app-set system cursor must win over GPUI's cursor".into());
                }
                update!(cx, |_p, window, _cx| MacSystemCursor::set_for_window(window, None))
                    .unwrap_or_else(|e| fail(format!("clearing the system cursor failed: {e:#}")));
                cursor_at(n3_uncovered.0, n3_uncovered.1 + 1.);
                if !poll_for!(1000, same_cursor(current_cursor(), open_hand)) {
                    fail("after clearing the system cursor, the native view's cursor must come back".into());
                }
                summary.push("cursor: app system cursor > native view cursor > GPUI cursor".into());
            } else {
                unverified.push("cursor precedence: GPUI's own cursor didn't follow the moved pointer".into());
            }
            unsafe { CGWarpMouseCursorPosition(pointer) };

            // 10. Keyboard: the text field.
            update!(cx, |p, window, cx| {
                let n1 = p.n1.as_ref().unwrap().focus_handle(cx);
                window.focus(&n1, cx)
            });
            wait_for!(500, is_descendant(first_responder(ns), field_ptr), "focusing the NativeView handle didn't make the field first responder".to_string());
            let text_before = field_text(&field);
            post_key(ns, "a", "a", 0, 0);
            post_key(ns, "b", "b", 11, 0);
            wait_for!(1000, field_text(&field) == format!("{text_before}ab"), format!("typed keys didn't reach the field: {:?}", field_text(&field)));
            if log.borrow().root_keys.iter().any(|k| k == "a" || k == "b") {
                fail("keys the field used were also dispatched to GPUI".into());
            }
            let typed = field_text(&field);
            post_key(ns, "k", "k", 40, COMMAND);
            wait_for!(500, log.borrow().reserved == 1, "the reserved cmd-K binding didn't apply while the field had keyboard input".to_string());
            post_key(ns, "\t", "\t", 48, 0);
            wait_for!(500, log.borrow().next == 1 && box_focused(cx) && first_responder(ns) == obj(ns.gpui_view), "reserved Tab didn't move keyboard input from the field to GPUI".to_string());
            post_key(ns, "x", "x", 7, 0);
            wait_for!(500, log.borrow().gpui_keys.iter().any(|k| k == "x"), "a key typed after Tab didn't reach GPUI's focused element".to_string());
            post_key(ns, "\u{F706}", "\u{F706}", 99, FUNCTION);
            wait_for!(500, log.borrow().ordinary == 1, "an ordinary GPUI binding (F3) didn't apply while GPUI had keyboard input".to_string());
            post_key(ns, "\u{19}", "\u{19}", 48, SHIFT);
            wait_for!(500, log.borrow().previous == 1 && is_descendant(first_responder(ns), field_ptr), "reserved Shift-Tab didn't return keyboard input to the field".to_string());
            if field_text(&field) != typed {
                fail(format!("reserved keys changed the field's text: {:?}", field_text(&field)));
            }
            // Informational: whether the field leaves an ordinary key to GPUI.
            let ordinary_before = log.borrow().ordinary;
            post_key(ns, "\u{F706}", "\u{F706}", 99, FUNCTION);
            sleep(200).await;
            let f3_reached_gpui = log.borrow().ordinary > ordinary_before;
            summary.push(format!(
                "field keys: typing reaches the field only, reserved cmd-K/Tab/Shift-Tab reach GPUI first, GPUI bindings work (F3 with the field focused reached GPUI: {f3_reached_gpui})"
            ));

            // 10b. A view that passes keys up, as a web view does.
            update!(cx, |p, window, cx| {
                let n3 = p.n3.as_ref().unwrap().focus_handle(cx);
                window.focus(&n3, cx)
            });
            wait_for!(500, first_responder(ns) == probe_view_ptr, "focusing the probe view's handle didn't make it first responder".to_string());
            let root_before = log.borrow().root_keys.len();
            post_key(ns, "q", "q", 12, 0);
            post_key(ns, "w", "w", 13, 0);
            wait_for!(1000, log.borrow().root_keys[root_before..].iter().any(|k| k == "w"), "a key the view left (w) wasn't dispatched to GPUI from its element".to_string());
            if !probe_view_saw("key:q") {
                fail("the probe view didn't receive the key it uses (q)".into());
            }
            if log.borrow().root_keys[root_before..].iter().any(|k| k == "q") {
                fail("a key the view used (q) was also dispatched to GPUI".into());
            }
            // R6: how soon a key the view leaves draws a GPUI frame.
            sleep(100).await;
            let frames_before = frame_count();
            let posted = Instant::now();
            post_key(ns, "w", "w", 13, 0);
            wait_for!(1000, frame_count() > frames_before, "a key the view left didn't draw a GPUI frame".to_string());
            let key_latency = posted.elapsed();
            let ordinary_before = log.borrow().ordinary;
            post_key(ns, "j", "j", 38, COMMAND);
            wait_for!(500, probe_view_saw("equivalent:j"), "cmd-J wasn't offered to the view as a key equivalent".to_string());
            sleep(100).await;
            if log.borrow().ordinary != ordinary_before {
                fail("the view performed cmd-J, but GPUI's ordinary cmd-J binding applied too".into());
            }
            post_key(ns, "l", "l", 37, COMMAND);
            wait_for!(500, probe_view_saw("equivalent:l") && log.borrow().ordinary == ordinary_before + 1, "cmd-L, which the view doesn't perform, didn't reach GPUI's binding after the view".to_string());
            let reserved_before = log.borrow().reserved;
            post_key(ns, "k", "k", 40, COMMAND);
            wait_for!(500, log.borrow().reserved == reserved_before + 1, "reserved cmd-K didn't apply with the probe view focused".to_string());
            if probe_view_saw_key("k") {
                fail("the probe view was given reserved cmd-K".into());
            }
            post_key(ns, "\u{7}", "g", 5, CONTROL);
            post_key(ns, "\u{8}", "h", 4, CONTROL);
            wait_for!(1000, log.borrow().chord == 1, "the reserved two-key binding (ctrl-G ctrl-H) didn't apply with the probe view focused".to_string());
            if probe_view_saw_key("g") || probe_view_saw_key("h") {
                fail("the probe view was given a key of a reserved two-key binding".into());
            }
            let refresh = update!(cx, |_p, window, cx| window.refresh_interval(cx));
            summary.push(format!(
                "probe view: keys it leaves reach GPUI from its element (a GPUI frame {:.1} ms after the key, refresh {}), key equivalents offered to it first, reserved keys and two-key bindings never",
                key_latency.as_secs_f64() * 1000.,
                refresh.map_or("unknown".to_string(), |r| format!("{:.1} ms", r.as_secs_f64() * 1000.))
            ));

            // 10c. A view that refuses first responder leaves the keys with GPUI.
            update!(cx, |p, window, cx| {
                let n2 = p.n2.as_ref().unwrap().focus_handle(cx);
                window.focus(&n2, cx)
            });
            sleep(300).await;
            if first_responder(ns) != obj(ns.gpui_view) {
                let holder = first_responder(ns);
                let class = if holder.is_null() {
                    "nil".to_string()
                } else {
                    unsafe { (*holder).class().name().to_string_lossy().into_owned() }
                };
                fail(format!("focusing a view that refuses first responder didn't leave keyboard input with GPUI's view (first responder: {class})"));
            }
            let root_before = log.borrow().root_keys.len();
            post_key(ns, "z", "z", 6, 0);
            wait_for!(500, log.borrow().root_keys[root_before..].iter().any(|k| k == "z"), "with a view that refuses first responder focused, GPUI didn't keep the keys".to_string());
            summary.push("a view that refuses first responder leaves the keys with GPUI".into());

            // 11. Composition ends when the field takes keyboard input.
            let frames_before = frame_count();
            update!(cx, |p, window, cx| {
                window.focus(&p.box_focus, cx);
                // Render again, so that the frame count shows the repaint.
                cx.notify();
            });
            wait_for!(500, first_responder(ns) == obj(ns.gpui_view), "GPUI's view didn't take keyboard input back".to_string());
            // The box registers its input handler as it paints focused, so the
            // composition waits for the frame that follows the focus change.
            wait_for!(500, frame_count() > frames_before, "no frame was drawn after focusing the GPUI box".to_string());
            // A click the input method doesn't take ends the composition (#621).
            set_marked_text(ns, "か");
            wait_for!(500, log.borrow().marked.is_some(), "setMarkedText on GPUI's view didn't reach the input handler".to_string());
            let unmarks = log.borrow().unmarks;
            post_click(ns, f64::from(BOX_RECT.0 + BOX_RECT.2 / 2.), f64::from(BOX_RECT.1 + BOX_RECT.3 / 2.));
            wait_for!(500, log.borrow().unmarks > unmarks && log.borrow().marked.is_none(), "a click didn't end GPUI's composition".to_string());
            summary.push("a click ends GPUI's composition".into());
            set_marked_text(ns, "か");
            wait_for!(500, log.borrow().marked.is_some(), "setMarkedText on GPUI's view didn't reach the input handler".to_string());
            let unmarks = log.borrow().unmarks;
            update!(cx, |p, window, cx| {
                let n1 = p.n1.as_ref().unwrap().focus_handle(cx);
                window.focus(&n1, cx)
            });
            wait_for!(500, log.borrow().unmarks > unmarks && log.borrow().marked.is_none(), "focusing the field didn't end GPUI's composition".to_string());
            summary.push("focusing the field ends GPUI's composition".into());

            // 12. Hidden while not painted.
            wait_for!(500, is_descendant(first_responder(ns), field_ptr), "the field didn't have keyboard input before hiding".to_string());
            change!(|p| p.show[0] = false);
            check_frames("N1 unpainted", ns, cx);
            if superview(superview(field_ptr)) != obj(ns.content_view) {
                fail("an unpainted native view must stay attached".into());
            }
            wait_for!(500, !is_descendant(first_responder(ns), field_ptr), "a hidden field kept keyboard input".to_string());
            if !focused(0, cx) {
                fail("hiding the field moved GPUI focus off its handle".into());
            }
            change!(|p| p.show[0] = true);
            check_frames("shown again", ns, cx);
            wait_for!(500, is_descendant(first_responder(ns), field_ptr), "the still-focused field didn't take keyboard input back when shown".to_string());
            summary.push("unpainted: hidden, attached, gives up and regains keyboard input".into());

            // 13. Window background: the last painted view's color.
            update!(cx, |p, _window, cx| {
                p.n1.as_ref().unwrap().set_background(rgb(0x123456), cx);
                p.n2.as_ref().unwrap().set_background(rgb(0x654321), cx);
            });
            change!(|_p| ());
            if !near(window_background(ns).0, rgb_of(0x654321)) {
                fail(format!("window background {:?}: expected N2's color (painted last)", window_background(ns)));
            }
            update!(cx, |p, _window, cx| p.n2.as_ref().unwrap().set_background(Hsla::transparent_black(), cx));
            change!(|_p| ());
            if !near(window_background(ns).0, rgb_of(0x123456)) {
                fail(format!("window background {:?}: expected N1's color once N2 has none", window_background(ns)));
            }
            update!(cx, |_p, window, _cx| window.set_background_appearance(WindowBackgroundAppearance::Transparent));
            change!(|_p| ());
            let (_, alpha) = window_background(ns);
            if alpha > 0.01 {
                fail(format!("a transparent window kept the native views' background (alpha {alpha})"));
            }
            update!(cx, |_p, window, _cx| window.set_background_appearance(WindowBackgroundAppearance::Opaque));
            change!(|_p| ());
            if !near(window_background(ns).0, rgb_of(0x123456)) {
                fail(format!("window background {:?}: expected N1's color again once opaque", window_background(ns)));
            }
            summary.push("window background follows the last painted view with a color, and resets on a transparent appearance".into());

            // 14. Resize.
            let width_before = bounds[0].get().map(|b| f32::from(b.size.width)).unwrap_or(0.);
            update!(cx, |_p, window, _cx| window.resize(size(px(WINDOW.0 + 160.), px(WINDOW.1 + 60.))));
            wait_for!(2000, bounds[0].get().is_some_and(|b| f32::from(b.size.width) >= width_before + 60.), "the window resize didn't re-lay out N1".to_string());
            change!(|_p| ());
            check_frames("after resize", ns, cx);
            summary.push("frames follow a window resize".into());

            // 15. Frames: baseline without native views, then with all of them (N2 moving).
            let display_rate = update!(cx, |_p, window, cx| window.refresh_interval(cx)).map(|i| 1.0 / i.as_secs_f64());
            let max_gap_since = |since: Instant| {
                let frames = frames.borrow();
                let recent: Vec<_> = frames.iter().filter(|t| **t >= since).collect();
                recent.windows(2).map(|p| p[1].duration_since(*p[0])).max().unwrap_or_default()
            };
            macro_rules! measure {
                ($label:expr) => {{
                    animate.set(true);
                    update!(cx, |_p, window, _cx| window.refresh());
                    sleep(750).await;
                    let start = Instant::now();
                    for _ in 0..20 {
                        sleep(100).await;
                        if !visible(cx) || !is_key_window(ns) {
                            inconclusive(format!("{}: the window was hidden or lost key status while measuring", $label));
                        }
                    }
                    let fps = count_since(start) as f64 / start.elapsed().as_secs_f64();
                    let gap = max_gap_since(start);
                    animate.set(false);
                    if fps < 45.0 {
                        fail(format!("{}: {fps:.1} fps, expected at least 45", $label));
                    }
                    if let Some(rate) = display_rate && fps < rate * 0.75 {
                        fail(format!("{}: {fps:.1} fps on a {rate:.0} Hz display, expected at least 75%", $label));
                    }
                    if gap > Duration::from_millis(250) {
                        fail(format!("{}: the main thread stalled {:.0} ms between frames", $label, gap.as_secs_f64() * 1000.));
                    }
                    fps
                }};
            }
            change!(|p| p.show = [false; 4]);
            change!(|_p| ());
            if !layer_is_opaque(ns) {
                fail("GPUI's layer stayed non-opaque after a scene without native views".into());
            }
            let baseline = measure!("without native views");
            change!(|p| p.show = [true; 4]);
            if layer_is_opaque(ns) {
                fail("GPUI's layer is opaque again although native views show".into());
            }
            let with_views = measure!("with native views, N2 moving every frame");
            sleep(500).await;
            let idle_start = Instant::now();
            sleep(1500).await;
            let idle = count_since(idle_start);
            if idle > 0 {
                fail(format!("an idle window with native views kept drawing: {idle} frames in 1.5 s"));
            }
            check_frames("after animating N2", ns, cx);
            summary.push(format!(
                "{with_views:.1} fps with native views (N2 moving; {baseline:.1} without, display {}), 0 frames idle; layer opaque only without native views",
                display_rate.map_or("unknown".to_string(), |r| format!("{r:.0} Hz"))
            ));

            // 16. WideGamutSdr is refused while a native view is attached (D1).
            let refused = update!(cx, |_p, window, _cx| window.set_color_mode(WindowColorMode::WideGamutSdr));
            match refused {
                Ok(status) => fail(format!("WideGamutSdr was accepted with native views attached: {status:?}")),
                Err(error) if !format!("{error:#}").contains(WIDE_SDR_REFUSAL) => {
                    fail(format!("WideGamutSdr refused without {WIDE_SDR_REFUSAL:?}: {error:#}"))
                }
                Err(_) => {}
            }
            let effective = update!(cx, |_p, window, _cx| window.color_status().effective());
            if effective != WindowColorMode::Default {
                fail(format!("the refused request changed the color mode to {effective:?}"));
            }

            // 17. Removal, including the view that has keyboard input.
            wait_for!(500, is_descendant(first_responder(ns), field_ptr), "the field didn't have keyboard input before removal".to_string());
            let containers = container_count(ns);
            change!(|p| p.n1 = None);
            if !superview(field_ptr).is_null() {
                fail("dropping the last NativeView handle must remove the view from its container".into());
            }
            if container_count(ns) != containers - 1 {
                fail(format!("dropping N1 left {} containers, expected {}", container_count(ns), containers - 1));
            }
            if first_responder(ns) != obj(ns.gpui_view) {
                fail("removing the focused field must give keyboard input to GPUI's view".into());
            }
            change!(|p| { p.n2 = None; p.n3 = None; p.n4 = None; });
            if [box_ptr, probe_view_ptr, layer_box_ptr].into_iter().any(|v| !superview(v).is_null())
                || container_count(ns) != containers - 4
            {
                fail("dropping N2, N3 and N4 didn't remove them".into());
            }
            summary.push("dropping the last handle removes the view and its container".into());

            // 16b. With no native views left: WideGamutSdr, then attaching must fail.
            let accepted = update!(cx, |_p, window, _cx| window.set_color_mode(WindowColorMode::WideGamutSdr));
            match accepted {
                Err(error) => summary.push(format!("WideGamutSdr refused with native views attached; without them this display doesn't offer it ({error:#})")),
                Ok(_) => {
                    change!(|_p| ());
                    let late = new_text_field();
                    let attached = update!(cx, |_p, window, cx| attach(&late, window, cx));
                    match attached {
                        Ok(_) => fail("a native view was attached to a WideGamutSdr window".into()),
                        Err(error) if !format!("{error:#}").contains(WIDE_SDR_REFUSAL) => {
                            fail(format!("attaching to a WideGamutSdr window failed without {WIDE_SDR_REFUSAL:?}: {error:#}"))
                        }
                        Err(_) => {}
                    }
                    update!(cx, |_p, window, _cx| window.set_color_mode(WindowColorMode::Default))
                        .unwrap_or_else(|e| fail(format!("switching back to Default failed: {e:#}")));
                    change!(|_p| ());
                    summary.push("WideGamutSdr refused with native views attached, accepted once they're gone, and attaching refused in WideGamutSdr".into());
                }
            }

            // 18. Closing a window whose native view has keyboard input.
            for (path, through_appkit) in [("performClose:", true), ("remove_window()", false)] {
                let late = new_text_field();
                let late_ptr = Retained::as_ptr(&late) as *mut AnyObject;
                let closing = cx
                    .open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                point(px(760.), px(80.)),
                                size(px(240.), px(120.)),
                            ))),
                            ..Default::default()
                        },
                        |window, cx| {
                            let view = attach(&late, window, cx)
                                .unwrap_or_else(|e| fail(format!("attaching a field to the window closed through {path}: {e:#}")));
                            cx.new(|_| Closing { view: Some(view) })
                        },
                    )
                    .unwrap_or_else(|e| fail(format!("opening the window closed through {path}: {e:#}")));
                sleep(300).await;
                let closing_ns = closing
                    .update(cx, |c, window, cx| {
                        window.activate_window();
                        let handle = c.view.as_ref().unwrap().focus_handle(cx);
                        window.focus(&handle, cx);
                        ns_objects(window)
                    })
                    .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));
                if !poll_for!(1000, is_descendant(first_responder(closing_ns), late_ptr)) {
                    inconclusive(format!("the window closed through {path} didn't give its field keyboard input (not key?)"));
                }
                if through_appkit {
                    unsafe {
                        let _: () = msg_send![obj(closing_ns.window), performClose: ptr::null_mut::<AnyObject>()];
                    }
                } else {
                    closing
                        .update(cx, |_, window, _| window.remove_window())
                        .unwrap_or_else(|e| fail(format!("window gone: {e:#}")));
                }
                wait_for!(1500, closing.update(cx, |_, _, _| ()).is_err() && superview(late_ptr).is_null(), format!("closing a window through {path} while its native view had keyboard input didn't close it and detach the view"));
            }
            make_key_and_order_front(ns);
            summary.push("closing a window whose native view has keyboard input (performClose:, remove_window()) detaches the view".into());

            let errors = CAPTURE.0.lock().unwrap().clone();
            if !errors.is_empty() {
                fail(format!("{} error(s) or failed renders logged:\n  {}", errors.len(), errors.join("\n  ")));
            }
            if !unverified.is_empty() {
                inconclusive(format!(
                    "every other check passed, but these weren't verified: {}. Passed: {}",
                    unverified.join("; "),
                    summary.join("; ")
                ));
            }
            pass(&summary);
        })
        .detach();
    });
    panic!("macOS native views probe ended without a verdict");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("macos_native_views requires macOS");
}
