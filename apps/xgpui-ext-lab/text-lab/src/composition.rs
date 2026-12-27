//! Two text fields, to see that a click ends an unfinished composition (#621).
use super::input::TextInput;
use gpui::{prelude::*, *};

pub(super) struct CompositionLab {
    first: Entity<TextInput>,
    second: Entity<TextInput>,
}

impl CompositionLab {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = cx.new(|cx| TextInput::new("", cx));
        let second = cx.new(|cx| TextInput::new("", cx));
        window.focus(&first.focus_handle(cx), cx);
        Self { first, second }
    }
}

impl Render for CompositionLab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x111827))
            .text_color(rgb(0xeff4fc))
            .font_family("IBM Plex Sans")
            .child(div().text_size(px(24.)).child("Composition and focus"))
            .child("macOS: in the first field, press Option-E (U.S. layout), click the second field and type e. It should read e, not é.")
            .child("With a Japanese IME (macOS, Windows, Wayland or X11 XIM): type a phrase without committing it, click the second field and type a. The phrase should stay in the first field only. On Windows and Linux, check that the first field keeps the unfinished phrase exactly once and its underline clears.")
            .child("First field")
            .child(self.first.clone())
            .child("Second field")
            .child(self.second.clone())
    }
}
