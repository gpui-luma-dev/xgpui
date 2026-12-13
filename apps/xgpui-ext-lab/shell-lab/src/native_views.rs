//! Native AppKit views inside a GPUI window (#583 package 08).
//!
//! GPUI 1.32.0 (zed#67311, zed#67316, zed#67686) shows platform views inside a
//! window through `gpui::NativeView`. Only macOS composites them. Elsewhere
//! this view opens a notice, because `just shell native-views` is listed on
//! every OS (lab views have no `platforms` filter).
//!
//! What to try (also printed in the window):
//! - Keyboard: an AppKit `NSTextField` sits between two GPUI text inputs. Type
//!   in each, use an input method (for example Japanese Kana), and press Tab
//!   and Shift-Tab to move between all three. Tab is a reserved action, so it
//!   reaches GPUI before the field. Cmd-K is reserved too and always counts.
//!   F3 is an ordinary binding: it counts while a GPUI input is focused, and
//!   with the field focused only if the field leaves the key. Cmd-A, cmd-C,
//!   cmd-V and cmd-X reach the field through the Edit menu's key equivalents.
//! - Compositing: an AppKit box (with a checkbox and a slider) sits inside a
//!   rounded GPUI scroll view. Scroll it: the box moves with GPUI content and
//!   is clipped to the scroll view's rectangle. A GPUI badge painted after it
//!   covers its corner and takes the clicks there. A red stripe painted before
//!   it never shows, because the view replaces what is beneath it.
//! - Cmd-Shift-P opens a GPUI popover over the text field. Escape returns focus.
//! - Drag the divider between the columns: both views follow GPUI layout.
//! - Buttons hide and show the views (hidden while not painted), remove and
//!   recreate the field (detached when its handle drops), round the box's own
//!   corners, cycle the catch-up background, wiggle the box every frame, and
//!   request WideGamutSdr, which is refused while a native view is attached.
//!
//! A `NativeView`'s focus handle can't be a tab stop, so Tab and Shift-Tab are
//! lab actions that move focus through the three inputs (#583 N11).

#[cfg(not(target_os = "macos"))]
pub(super) fn open(cx: &mut gpui::App) -> anyhow::Result<()> {
    use gpui::{prelude::*, *};

    struct Notice;

    impl Render for Notice {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .bg(rgb(0xf6f8fa))
                .text_color(rgb(0x17212b))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .child("Native views (macOS only)"),
                )
                .child(format!(
                    "GPUI composites native platform views only on macOS. On {}, \
                     NativeView::new returns an error, so this view has nothing to show.",
                    std::env::consts::OS
                ))
                .child(
                    "On a Mac, `just shell native-views` shows an AppKit text field, \
                     checkbox and slider inside GPUI layout.",
                )
        }
    }

    let bounds = Bounds::centered(None, size(px(560.), px(220.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Native views".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|_| Notice),
    )?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) use appkit::open;

#[cfg(target_os = "macos")]
mod appkit {
    use crate::input::{self, TextInput};
    use anyhow::{Context as _, Result};
    use gpui::{prelude::*, *};
    use objc2::{
        Encode, Encoding, class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyObject, Bool},
    };
    use objc2_foundation::NSString;
    use std::{collections::VecDeque, ffi::c_void, ptr::NonNull, time::Duration};

    actions!(
        native_views_lab,
        [
            NextField,
            PreviousField,
            CountReserved,
            CountOrdinary,
            TogglePopover,
            DismissPopover,
            Quit,
            MenuCut,
            MenuCopy,
            MenuPaste,
            MenuSelectAll,
        ]
    );

    const CONTEXT: &str = "NativeViewsLab";
    const POPOVER_CONTEXT: &str = "NativeViewsPopover";
    /// A context no element sets. Edit menu bindings live here so the menu
    /// shows their key equivalents (which AppKit sends to the field as `copy:`
    /// and friends) while GPUI never dispatches them itself.
    const MENU_ONLY_CONTEXT: &str = "NativeViewsLabMenuOnly";

    const BG: u32 = 0xf6f8fa;
    const PANEL: u32 = 0xe4eaf0;
    const TEXT: u32 = 0x17212b;
    const MUTED: u32 = 0x52606d;
    const ACCENT: u32 = 0x3e7bfa;
    const STRIPE: u32 = 0xd64545;
    const BOX_FILL: [f64; 3] = [0.18, 0.44, 0.31];

    /// Catch-up colors for `NativeView::set_background`, in cycle order.
    const BACKGROUNDS: &[(&str, Option<u32>)] = &[
        ("panel color (blends in)", Some(PANEL)),
        ("magenta (shows the catch-up strip)", Some(0xff00ff)),
        ("none (window black)", None),
    ];

    // AppKit geometry, declared locally so the lab needs no extra objc2 crates.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CgPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgSize {
        width: f64,
        height: f64,
    }
    unsafe impl Encode for CgSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CgRect {
        origin: CgPoint,
        size: CgSize,
    }
    unsafe impl Encode for CgRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[CgPoint::ENCODING, CgSize::ENCODING]);
    }
    fn rect(x: f64, y: f64, width: f64, height: f64) -> CgRect {
        CgRect {
            origin: CgPoint { x, y },
            size: CgSize { width, height },
        }
    }

    /// A native view and the AppKit object behind it.
    struct AppKitView {
        handle: NativeView,
        object: Retained<AnyObject>,
    }

    impl AppKitView {
        /// # Safety
        ///
        /// `object` must be an `NSView` in no view hierarchy, on the main thread.
        unsafe fn attach(
            object: Retained<AnyObject>,
            window: &mut Window,
            cx: &mut App,
        ) -> Result<Self> {
            let handle =
                unsafe { NativeView::new(NonNull::from(&*object).cast::<c_void>(), window, cx) }
                    .context("attaching an AppKit view")?;
            Ok(Self { handle, object })
        }

        fn focus_handle(&self, cx: &App) -> FocusHandle {
            Focusable::focus_handle(&self.handle, cx)
        }
    }

    /// The parts of the AppKit box the lab reads back.
    struct BoxParts {
        view: AppKitView,
        checkbox: Retained<AnyObject>,
        slider: Retained<AnyObject>,
    }

    struct NativeViewsLab {
        focus: FocusHandle,
        before: Entity<TextInput>,
        after: Entity<TextInput>,
        field: Option<AppKitView>,
        appkit_box: Option<BoxParts>,
        show_native: bool,
        round_box: bool,
        background: usize,
        wiggle: bool,
        frame: u64,
        scroll: ScrollHandle,
        reserved_count: usize,
        ordinary_count: usize,
        badge_clicks: usize,
        popover_clicks: usize,
        popover_return: Option<FocusHandle>,
        keys_left_by_field: VecDeque<String>,
        left_width: Pixels,
        dragging_divider: bool,
        first_responder: SharedString,
        checkbox_on: bool,
        slider_value: f64,
        wide_sdr: SharedString,
        _poll: Task<()>,
    }

    pub(crate) fn open(cx: &mut App) -> Result<()> {
        input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("tab", NextField, Some(CONTEXT)),
            KeyBinding::new("shift-tab", PreviousField, Some(CONTEXT)),
            KeyBinding::new("cmd-k", CountReserved, Some(CONTEXT)),
            KeyBinding::new("f3", CountOrdinary, Some(CONTEXT)),
            KeyBinding::new("cmd-shift-p", TogglePopover, Some(CONTEXT)),
            KeyBinding::new("escape", DismissPopover, Some(POPOVER_CONTEXT)),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-x", MenuCut, Some(MENU_ONLY_CONTEXT)),
            KeyBinding::new("cmd-c", MenuCopy, Some(MENU_ONLY_CONTEXT)),
            KeyBinding::new("cmd-v", MenuPaste, Some(MENU_ONLY_CONTEXT)),
            KeyBinding::new("cmd-a", MenuSelectAll, Some(MENU_ONLY_CONTEXT)),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // The OS actions become `cut:`, `copy:`, `paste:` and `selectAll:` sent to
        // the first responder, which is the field's editor while it has keyboard
        // input. While GPUI has it, no responder takes them and the keys reach
        // GPUI's own bindings (the text inputs' Copy, Paste and so on).
        cx.set_menus([
            Menu::new("Shell lab").items([MenuItem::action("Quit", Quit)]),
            Menu::new("Edit").items([
                MenuItem::os_action("Cut", MenuCut, OsAction::Cut),
                MenuItem::os_action("Copy", MenuCopy, OsAction::Copy),
                MenuItem::os_action("Paste", MenuPaste, OsAction::Paste),
                MenuItem::os_action("Select All", MenuSelectAll, OsAction::SelectAll),
            ]),
        ]);

        let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
        let handle = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Native views".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| NativeViewsLab::new(window, cx)),
        )?;
        handle.update(cx, |lab, window, cx| {
            window.focus(&lab.before.focus_handle(cx), cx);
        })?;
        Ok(())
    }

    impl NativeViewsLab {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let field = Self::new_field(window, cx);
            let appkit_box = Self::new_box(window, cx);
            let poll = cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                        break;
                    }
                }
            });
            let mut lab = Self {
                focus: cx.focus_handle(),
                before: cx.new(|cx| TextInput::new("", cx)),
                after: cx.new(|cx| TextInput::new("", cx)),
                field,
                appkit_box,
                show_native: true,
                round_box: false,
                background: 0,
                wiggle: false,
                frame: 0,
                scroll: ScrollHandle::new(),
                reserved_count: 0,
                ordinary_count: 0,
                badge_clicks: 0,
                popover_clicks: 0,
                popover_return: None,
                keys_left_by_field: VecDeque::new(),
                left_width: px(420.),
                dragging_divider: false,
                first_responder: "".into(),
                checkbox_on: false,
                slider_value: 0.,
                wide_sdr: "not requested".into(),
                _poll: poll,
            };
            lab.apply_background(cx);
            lab
        }

        fn new_field(window: &mut Window, cx: &mut App) -> Option<AppKitView> {
            // SAFETY: AppKit classes used as documented, on the main thread; the
            // field is new, so in no view hierarchy.
            let view = unsafe {
                let field: Retained<AnyObject> =
                    msg_send![class!(NSTextField), textFieldWithString: &*NSString::from_str("")];
                let placeholder = NSString::from_str("AppKit NSTextField");
                let _: () = msg_send![&*field, setPlaceholderString: &*placeholder];
                AppKitView::attach(field, window, cx)
            };
            match view {
                Ok(view) => {
                    // Tab, Shift-Tab, cmd-K and cmd-shift-P must work whatever the
                    // field does with keys, so GPUI sees them first.
                    view.handle.reserve_action::<NextField>();
                    view.handle.reserve_action::<PreviousField>();
                    view.handle.reserve_action::<CountReserved>();
                    view.handle.reserve_action::<TogglePopover>();
                    Some(view)
                }
                Err(error) => {
                    log::error!("{error:#}");
                    None
                }
            }
        }

        fn new_box(window: &mut Window, cx: &mut App) -> Option<BoxParts> {
            // SAFETY: AppKit classes used as documented, on the main thread; the
            // box is new, so in no view hierarchy.
            let parts = unsafe {
                let appkit_box: Allocated<AnyObject> = msg_send![class!(NSBox), alloc];
                let appkit_box: Retained<AnyObject> =
                    msg_send![appkit_box, initWithFrame: rect(0., 0., 320., 120.)];
                let _: () = msg_send![&*appkit_box, setBoxType: 4usize]; // NSBoxCustom
                let _: () = msg_send![&*appkit_box, setTitlePosition: 0usize]; // NSNoTitle
                let _: () = msg_send![&*appkit_box, setBorderWidth: 0.0f64];
                let [r, g, b] = BOX_FILL;
                let fill: Retained<AnyObject> = msg_send![
                    class!(NSColor),
                    colorWithSRGBRed: r,
                    green: g,
                    blue: b,
                    alpha: 1.0f64
                ];
                let _: () = msg_send![&*appkit_box, setFillColor: &*fill];
                let _: () = msg_send![
                    &*appkit_box,
                    setContentViewMargins: CgSize { width: 14., height: 12. }
                ];
                let content: *mut AnyObject = msg_send![&*appkit_box, contentView];

                let checkbox: Allocated<AnyObject> = msg_send![class!(NSButton), alloc];
                let checkbox: Retained<AnyObject> =
                    msg_send![checkbox, initWithFrame: rect(0., 58., 280., 22.)];
                let _: () = msg_send![&*checkbox, setButtonType: 3usize]; // NSButtonTypeSwitch
                let title = NSString::from_str("An AppKit checkbox");
                let _: () = msg_send![&*checkbox, setTitle: &*title];
                // NSViewWidthSizable | NSViewMinYMargin: stays at the top.
                let _: () = msg_send![&*checkbox, setAutoresizingMask: 2usize | 8];

                let slider: Allocated<AnyObject> = msg_send![class!(NSSlider), alloc];
                let slider: Retained<AnyObject> =
                    msg_send![slider, initWithFrame: rect(0., 18., 280., 24.)];
                let _: () = msg_send![&*slider, setMinValue: 0.0f64];
                let _: () = msg_send![&*slider, setMaxValue: 100.0f64];
                let _: () = msg_send![&*slider, setDoubleValue: 40.0f64];
                let _: () = msg_send![&*slider, setAutoresizingMask: 2usize];

                let _: () = msg_send![content, addSubview: &*checkbox];
                let _: () = msg_send![content, addSubview: &*slider];
                AppKitView::attach(appkit_box, window, cx).map(|view| BoxParts {
                    view,
                    checkbox,
                    slider,
                })
            };
            parts.map_err(|error| log::error!("{error:#}")).ok()
        }

        /// Reads AppKit state that GPUI isn't told about.
        fn poll(&mut self, cx: &mut Context<Self>) {
            let first_responder = self.describe_first_responder();
            // SAFETY: The controls are live, on the main thread.
            let (checkbox_on, slider_value) = match &self.appkit_box {
                Some(parts) => unsafe {
                    let state: isize = msg_send![&*parts.checkbox, state];
                    let value: f64 = msg_send![&*parts.slider, doubleValue];
                    (state == 1, value)
                },
                None => (false, 0.),
            };
            if first_responder != self.first_responder
                || checkbox_on != self.checkbox_on
                || slider_value != self.slider_value
            {
                self.first_responder = first_responder;
                self.checkbox_on = checkbox_on;
                self.slider_value = slider_value;
                cx.notify();
            }
        }

        /// Which view the window's first responder is, or is inside.
        fn describe_first_responder(&self) -> SharedString {
            let any_view = self
                .field
                .as_ref()
                .map(|field| &field.object)
                .or(self.appkit_box.as_ref().map(|parts| &parts.view.object));
            let Some(any_view) = any_view else {
                return "no AppKit view attached".into();
            };
            // SAFETY: The views are live and in the window, on the main thread.
            unsafe {
                let ns_window: *mut AnyObject = msg_send![&**any_view, window];
                if ns_window.is_null() {
                    return "not in a window".into();
                }
                let responder: *mut AnyObject = msg_send![ns_window, firstResponder];
                if responder.is_null() {
                    return "none".into();
                }
                let is_view: Bool = msg_send![responder, isKindOfClass: class!(NSView)];
                let inside = |view: &AnyObject| -> bool {
                    if !is_view.as_bool() {
                        return false;
                    }
                    let inside: Bool = msg_send![responder, isDescendantOf: view];
                    inside.as_bool()
                };
                let class_name: Retained<NSString> = msg_send![responder, className];
                let where_ = if self.field.as_ref().is_some_and(|f| inside(&f.object)) {
                    "inside the AppKit field"
                } else if self
                    .appkit_box
                    .as_ref()
                    .is_some_and(|parts| inside(&parts.view.object))
                {
                    "inside the AppKit box"
                } else if responder == ns_window {
                    "the window itself"
                } else {
                    "GPUI's view"
                };
                format!("{class_name} ({where_})").into()
            }
        }

        fn focus_ring(&self, cx: &App) -> Vec<FocusHandle> {
            let mut ring = vec![self.before.focus_handle(cx)];
            if self.show_native
                && let Some(field) = &self.field
            {
                ring.push(field.focus_handle(cx));
            }
            ring.push(self.after.focus_handle(cx));
            ring
        }

        fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
            let ring = self.focus_ring(cx);
            let current = ring.iter().position(|handle| handle.is_focused(window));
            let next = match (current, forward) {
                (Some(index), true) => (index + 1) % ring.len(),
                (Some(index), false) => (index + ring.len() - 1) % ring.len(),
                (None, _) => 0,
            };
            window.focus(&ring[next], cx);
            cx.notify();
        }

        fn field_focused(&self, window: &Window, cx: &App) -> bool {
            self.field
                .as_ref()
                .is_some_and(|field| field.focus_handle(cx).is_focused(window))
        }

        fn focus_name(&self, window: &Window, cx: &App) -> &'static str {
            if self.before.focus_handle(cx).is_focused(window) {
                "first GPUI input"
            } else if self.after.focus_handle(cx).is_focused(window) {
                "second GPUI input"
            } else if self.field_focused(window, cx) {
                "AppKit field (its NativeView handle)"
            } else if self.popover_return.is_some() {
                "GPUI popover"
            } else {
                "nothing tracked"
            }
        }

        fn apply_background(&mut self, cx: &mut Context<Self>) {
            let color = match BACKGROUNDS[self.background].1 {
                Some(color) => Hsla::from(rgb(color)),
                None => Hsla::transparent_black(),
            };
            if let Some(field) = &self.field {
                field.handle.set_background(color, cx);
            }
            if let Some(parts) = &self.appkit_box {
                parts.view.handle.set_background(color, cx);
            }
        }

        fn set_box_corners(&mut self) {
            if let Some(parts) = &self.appkit_box {
                let radius = if self.round_box { 14.0f64 } else { 0.0 };
                // SAFETY: The box is live, on the main thread.
                unsafe {
                    let _: () = msg_send![&*parts.view.object, setCornerRadius: radius];
                }
            }
        }

        fn request_wide_sdr(&mut self, window: &mut Window) {
            // WideGamutSdr is refused while a native view is attached (#583 D1).
            self.wide_sdr = match window.set_color_mode(WindowColorMode::WideGamutSdr) {
                Ok(status) => format!("accepted: {status:?}").into(),
                Err(error) => format!("refused: {error:#}").into(),
            };
        }

        fn toggle_popover(
            &mut self,
            _: &TogglePopover,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            if self.popover_return.is_some() {
                self.dismiss_popover(&DismissPopover, window, cx);
                return;
            }
            self.popover_return = Some(window.focused(cx).unwrap_or_else(|| self.focus.clone()));
            window.focus(&self.focus, cx);
            cx.notify();
        }

        fn dismiss_popover(
            &mut self,
            _: &DismissPopover,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            if let Some(previous) = self.popover_return.take() {
                window.focus(&previous, cx);
                cx.notify();
            }
        }

        fn button(
            id: &'static str,
            label: impl Into<SharedString>,
            on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(0xd9e2ec))
                .hover(|style| style.bg(rgb(0xc4d3e3)))
                .cursor_pointer()
                .child(label.into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                    cx.notify();
                }))
        }

        fn render_keyboard(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl IntoElement + use<> {
            let field = self
                .field
                .as_ref()
                .filter(|_| self.show_native)
                .map(|field| field.handle.clone());
            let field_focused = self.field_focused(window, cx);
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .child("Keyboard"),
                )
                .child(div().text_color(rgb(MUTED)).child(
                    "Tab / Shift-Tab: GPUI input, AppKit field, GPUI input (reserved, so \
                     the field never sees Tab). Try an input method in each.",
                ))
                .child(self.before.clone())
                .child(
                    div()
                        .h(px(30.))
                        .rounded_sm()
                        .border_2()
                        .border_color(if field_focused {
                            rgb(ACCENT)
                        } else {
                            rgb(PANEL)
                        })
                        // A `NativeView` is a full-size element.
                        .when_some(field, |this, field| this.child(field))
                        .when(self.field.is_none(), |this| {
                            this.child("The AppKit field was removed.")
                        }),
                )
                .child(self.after.clone())
                .child(format!("GPUI focus: {}", self.focus_name(window, cx)))
                .child(format!("AppKit first responder: {}", self.first_responder))
                .child(format!(
                    "cmd-K (reserved, always GPUI first): {}    F3 (ordinary): {}",
                    self.reserved_count, self.ordinary_count
                ))
                .child(format!(
                    "Keys the AppKit field left for GPUI: {}",
                    self.keys_left_by_field
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ")
                ))
                .child(div().text_color(rgb(MUTED)).child(
                    "cmd-A / cmd-C / cmd-V / cmd-X: the Edit menu's key equivalents go to the \
                     field while it has keyboard input, and to the GPUI inputs' own bindings \
                     otherwise. cmd-shift-P opens a GPUI popover over the field.",
                ))
        }

        fn render_compositing(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
            let appkit_box = self
                .appkit_box
                .as_ref()
                .filter(|_| self.show_native)
                .map(|parts| parts.view.handle.clone());
            let width = if self.wiggle {
                // Moves and resizes the box every frame, so the catch-up strip
                // (the background color) shows while AppKit follows.
                px(220. + 60. * ((self.frame as f32) / 9.).sin().abs())
            } else {
                px(280.)
            };
            let row = |index: usize| {
                div()
                    .h(px(28.))
                    .px_3()
                    .flex()
                    .items_center()
                    .bg(if index.is_multiple_of(2) {
                        rgb(0xf0f4f8)
                    } else {
                        rgb(0xe8eef4)
                    })
                    .child(format!("GPUI row {index}"))
            };
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .child("Compositing"),
                )
                .child(div().text_color(rgb(MUTED)).child(
                    "Scroll: the AppKit box moves with GPUI content and is clipped to the \
                     scroll view's rectangle (content masks have no rounded corners). The red \
                     stripe is painted before the box and never shows; the blue badge is \
                     painted after it and covers it, and takes clicks there.",
                ))
                .child(
                    div()
                        .id("native-views-scroll")
                        .h(px(330.))
                        .rounded_xl()
                        .border_1()
                        .border_color(rgb(0x9aa5b1))
                        .bg(rgb(PANEL))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children((0..6).map(row))
                        .child(
                            div().relative().flex_shrink_0().h(px(140.)).p_3().child(
                                div()
                                    .relative()
                                    .w(width)
                                    .h_full()
                                    // Painted before the view: the view replaces it.
                                    .bg(rgb(STRIPE))
                                    .when_some(appkit_box, |this, view| this.child(view))
                                    .child(
                                        div()
                                            .id("badge")
                                            .absolute()
                                            .top(px(-8.))
                                            .right(px(-24.))
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .bg(rgb(ACCENT))
                                            .text_color(white())
                                            .occlude()
                                            .cursor_pointer()
                                            .child(format!(
                                                "GPUI badge, {} clicks",
                                                self.badge_clicks
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.badge_clicks += 1;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                        )
                        .children((6..24).map(row)),
                )
                .child(format!(
                    "AppKit checkbox: {}    AppKit slider: {:.0}",
                    if self.checkbox_on { "on" } else { "off" },
                    self.slider_value
                ))
                .child(format!(
                    "Catch-up background: {}",
                    BACKGROUNDS[self.background].0
                ))
                .child(format!("WideGamutSdr: {}", self.wide_sdr))
        }

        fn render_controls(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(Self::button(
                    "toggle-native",
                    if self.show_native {
                        "Hide native views"
                    } else {
                        "Show native views"
                    },
                    |this, _, _| this.show_native = !this.show_native,
                    cx,
                ))
                .child(Self::button(
                    "remove-field",
                    if self.field.is_some() {
                        "Remove the AppKit field"
                    } else {
                        "Recreate the AppKit field"
                    },
                    |this, window, cx| {
                        if this.field.take().is_none() {
                            this.field = Self::new_field(window, cx);
                            this.apply_background(cx);
                        }
                    },
                    cx,
                ))
                .child(Self::button(
                    "remove-box",
                    if self.appkit_box.is_some() {
                        "Remove the AppKit box"
                    } else {
                        "Recreate the AppKit box"
                    },
                    |this, window, cx| {
                        if this.appkit_box.take().is_none() {
                            this.appkit_box = Self::new_box(window, cx);
                            this.set_box_corners();
                            this.apply_background(cx);
                        }
                    },
                    cx,
                ))
                .child(Self::button(
                    "round-box",
                    if self.round_box {
                        "Square the box's own corners"
                    } else {
                        "Round the box's own corners"
                    },
                    |this, _, _| {
                        this.round_box = !this.round_box;
                        this.set_box_corners();
                    },
                    cx,
                ))
                .child(Self::button(
                    "background",
                    "Next catch-up background",
                    |this, _, cx| {
                        this.background = (this.background + 1) % BACKGROUNDS.len();
                        this.apply_background(cx);
                    },
                    cx,
                ))
                .child(Self::button(
                    "wiggle",
                    if self.wiggle {
                        "Stop wiggling"
                    } else {
                        "Wiggle the box every frame"
                    },
                    |this, _, _| this.wiggle = !this.wiggle,
                    cx,
                ))
                .child(Self::button(
                    "wide-sdr",
                    "Request WideGamutSdr",
                    |this, window, _| this.request_wide_sdr(window),
                    cx,
                ))
                .child(Self::button(
                    "default-color",
                    "Back to the default color mode",
                    |this, window, _| {
                        this.wide_sdr = match window.set_color_mode(WindowColorMode::Default) {
                            Ok(_) => "default".into(),
                            Err(error) => format!("default refused: {error:#}").into(),
                        };
                    },
                    cx,
                ))
        }

        fn render_popover(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
            deferred(
                anchored().position(point(px(140.), px(150.))).child(
                    div()
                        .id("popover")
                        .key_context(POPOVER_CONTEXT)
                        .track_focus(&self.focus)
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                            this.dismiss_popover(&DismissPopover, window, cx)
                        }))
                        .w(px(320.))
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .rounded_lg()
                        .shadow_xl()
                        .bg(rgb(0x1f2933))
                        .text_color(white())
                        .child("A GPUI popover over the AppKit field")
                        .child(
                            div()
                                .id("popover-button")
                                .p_2()
                                .rounded_md()
                                .bg(rgb(ACCENT))
                                .cursor_pointer()
                                .child(format!("Clicked {} times", self.popover_clicks))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.popover_clicks += 1;
                                    cx.notify();
                                })),
                        )
                        .child("Escape returns focus to where it was."),
                ),
            )
            .with_priority(1)
        }
    }

    impl Render for NativeViewsLab {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.wiggle {
                self.frame += 1;
                window.request_animation_frame();
            }
            let left = self.render_keyboard(window, cx);
            let right = self.render_compositing(cx);
            let controls = self.render_controls(cx);
            div()
                .key_context(CONTEXT)
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(BG))
                .text_color(rgb(TEXT))
                .text_sm()
                .on_action(
                    cx.listener(|this, _: &NextField, window, cx| {
                        this.move_focus(true, window, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &PreviousField, window, cx| {
                    this.move_focus(false, window, cx)
                }))
                .on_action(cx.listener(|this, _: &CountReserved, _, cx| {
                    this.reserved_count += 1;
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &CountOrdinary, _, cx| {
                    this.ordinary_count += 1;
                    cx.notify();
                }))
                .on_action(cx.listener(Self::toggle_popover))
                .on_action(cx.listener(Self::dismiss_popover))
                // Keys the field didn't use are dispatched from its element.
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if this.field_focused(window, cx) {
                        this.keys_left_by_field
                            .push_back(event.keystroke.unparse(OperatingSystem::Mac));
                        while this.keys_left_by_field.len() > 8 {
                            this.keys_left_by_field.pop_front();
                        }
                        cx.notify();
                    }
                }))
                .child(div().p_4().child(controls))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(div().flex_none().w(self.left_width).p_4().child(left))
                        .child(
                            div()
                                .id("divider")
                                .flex_none()
                                .w(px(6.))
                                .h_full()
                                .bg(rgb(0x9aa5b1))
                                .cursor_col_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.dragging_divider = true;
                                        cx.notify();
                                    }),
                                ),
                        )
                        .child(div().flex_1().min_w_0().p_4().child(right)),
                )
                .when(self.popover_return.is_some(), |this| {
                    this.child(self.render_popover(cx))
                })
                // Native views block the mouse from everything behind them, so a
                // drag that can cross them is followed by an element in front.
                .when(self.dragging_divider, |this| {
                    this.child(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .cursor_col_resize()
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                this.left_width =
                                    (event.position.x - px(3.)).clamp(px(260.), px(700.));
                                cx.notify();
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dragging_divider = false;
                                    cx.notify();
                                }),
                            ),
                    )
                })
        }
    }
}
