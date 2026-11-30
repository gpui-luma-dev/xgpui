use gpui::{App, Div, FocusHandle, KeyDownEvent, Stateful, Window, div, prelude::*, px, rgb};
use xgpui_parley::{InlineBadge, typeset};

gpui::actions!(inline_chips, [ShowRelease]);
const TEXT: &str = "Release דוח Public Beta is available.";

struct Demo {
    focus: FocusHandle,
    activations: usize,
}

pub(super) fn demo(window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let state = window.use_state(cx, |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Demo {
            focus,
            activations: 0,
        }
    });
    let count = state.read(cx).activations;
    let start = TEXT.find("Public Beta").unwrap();
    let chip = InlineBadge::new(start..start + "Public Beta".len(), rgb(0x365984))
        .with_action("public-beta", ShowRelease);
    let label = typeset(TEXT)
        .with_inline_badges([chip])
        .unwrap()
        .selectable("release");
    div()
        .id("inline-chips")
        .size_full()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .font_family("IBM Plex Sans")
        .track_focus(&state.read(cx).focus)
        .on_key_down(|event: &KeyDownEvent, window, cx| {
            let modifiers = event.keystroke.modifiers;
            if event.keystroke.key == "tab"
                && !modifiers.control
                && !modifiers.alt
                && !modifiers.platform
            {
                if modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
            }
        })
        .on_action(move |_: &ShowRelease, _, cx| {
            state.update(cx, |demo, cx| {
                demo.activations += 1;
                cx.notify();
            })
        })
        .child(div().text_size(px(24.)).child("Interactive inline chips"))
        .child("Click Public Beta, or press Tab and activate it with Enter or Space.")
        .child(
            "Drag from Public Beta to the end and copy. The activation count should stay the same.",
        )
        .child(
            div()
                .w(px(190.))
                .p_3()
                .bg(rgb(0x1f2937))
                .text_size(px(20.))
                .child(label),
        )
        .child(
            div()
                .debug_selector(move || format!("chip-activations-{count}"))
                .child(format!("Activations: {count}")),
        )
}
