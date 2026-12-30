//! Lab-local examples of transition and travel timing on ordinary GPUI boxes.
use crate::examples::Examples;
use gpui::{prelude::*, *};
use web_time::Instant;
use xgpui_curve::{
    func::{Easing, StepPosition},
    geom::{Affine, Rect, rounded_rect_path},
    gpui_paint::stroke_path,
    measure::{MeasuredPath, PathEffect},
};

pub(super) fn caption(title: &'static str, timing: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().text_sm().text_color(rgb(0x52617a)).child(timing))
}

pub(super) fn gallery(
    sweep: impl IntoElement,
    expanded: bool,
    running: bool,
    opacity: f32,
    cx: &Context<Examples>,
) -> impl IntoElement {
    use xgpui_shader::BoxStyles;
    let row = || div().flex().gap_4().w_full();
    let card = || {
        div()
            .flex()
            .flex_1()
            .min_w(px(440.))
            .h(px(130.))
            .items_center()
            .justify_between()
            .px_6()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0xdde4ef))
    };
    let sample = |id: &'static str| {
        div()
            .id(id)
            .debug_selector(|| id.into())
            .flex()
            .items_center()
            .justify_center()
            .w(px(150.))
            .h(px(48.))
            .rounded(px(12.))
            .bg(rgb(0xf5f7fc))
            .text_color(rgb(0x1f3351))
    };
    let hover = sample("highlight")
        .focusable()
        .tab_stop(true)
        .paint_above(vec![Transition::Hover(false).into()])
        .hover(|s| s.paint_above(vec![Transition::Hover(true).into()]))
        .focus_visible(|s| s.paint_above(vec![Transition::Hover(true).into()]))
        .child("Hover here");
    let frame = sample("reveal")
        .cursor_pointer()
        .paint_above(vec![Transition::Frame(expanded).into()])
        .on_click(cx.listener(|this, _, _, cx| {
            this.shadow.expanded = !this.shadow.expanded;
            cx.notify();
        }))
        .child(if expanded { "Collapse" } else { "Reveal frame" });
    let moving = |id, kind, label: &'static str| {
        sample(id)
            .paint_above(vec![Travel { kind, running }.into()])
            .child(label)
    };
    div()
        .id("border-gallery")
        .size_full()
        .overflow_scroll()
        .p_4()
        .bg(rgb(0xeff3fa))
        .rounded_xl()
        .text_color(rgb(0x22304a))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .min_w(px(920.))
                .child(sweep)
                .child(
                    row()
                        .child(
                            card()
                                .child(caption("Hover highlight", "Ease-out · 150 ms"))
                                .child(div().opacity(opacity).child(hover)),
                        )
                        .child(
                            card()
                                .child(caption("Frame reveal", "Ease-in-out · 200 ms"))
                                .child(div().opacity(opacity).child(frame)),
                        ),
                )
                .child(
                    row()
                        .child(
                            card()
                                .child(caption("Marching dashes", "Linear · 400 ms per dash"))
                                .child(div().opacity(opacity).child(moving(
                                    "march",
                                    Pattern::Dashes,
                                    "Synchronizing",
                                ))),
                        )
                        .child(
                            card()
                                .child(caption("Segmented chase", "24 steps · 100 ms each"))
                                .child(div().opacity(opacity).child(moving(
                                    "chase",
                                    Pattern::Chase,
                                    "Processing",
                                ))),
                        ),
                ),
        )
}

// Preserve the current value when an interaction reverses mid-transition.
#[derive(Default)]
struct Tween {
    from: f32,
    target: bool,
    start: Option<Instant>,
}
impl Tween {
    fn value(&mut self, now: Instant, target: bool, ms: f32, easing: Easing, reduced: bool) -> f32 {
        let end = if self.target { 1. } else { 0. };
        let mut value = end;
        if let Some(start) = self.start {
            let t = now.duration_since(start).as_secs_f32() * 1000. / ms;
            if t >= 1. {
                self.start = None;
            } else {
                value = self.from + (end - self.from) * easing.eval(t as f64) as f32;
            }
        }
        if target != self.target {
            self.from = value;
            self.target = target;
            self.start = Some(now);
        }
        if reduced {
            self.start = None;
            return if target { 1. } else { 0. };
        }
        value
    }
}
enum Transition {
    Hover(bool),
    Frame(bool),
}
impl BoxPainter for Transition {
    fn paint(&self, a: &PaintedBox, w: &mut Window, cx: &mut App) {
        let Some(id) = a.element_id else { return };
        let (target, ms, easing) = match *self {
            Self::Hover(on) => (on, 150., Easing::EASE_OUT),
            Self::Frame(on) => (on, 200., Easing::EASE_IN_OUT),
        };
        let t = w.with_element_state(id, |state: Option<Tween>, w| {
            let mut tween = state.unwrap_or_default();
            let t = tween.value(Instant::now(), target, ms, easing, cx.reduce_motion());
            if tween.start.is_some() {
                w.request_animation_frame();
            }
            (t, tween)
        });
        let ring = |w: &mut Window, grow: f32, width: f32, color: Hsla| {
            let mut path = PathBuilder::stroke(px(width));
            a.trace(px(grow), &mut path);
            if let Ok(path) = path.build() {
                w.paint_path(path, color);
            }
        };
        ring(w, -0.75, 1.5, rgb(0xc2cee1).into());
        if t > 0. {
            match self {
                Self::Hover(_) => {
                    ring(w, -1., 2., rgb(0x2864dc).opacity(t).into());
                    ring(w, 3., 5., rgb(0x659aff).opacity(0.32 * t).into());
                }
                Self::Frame(_) => ring(
                    w,
                    -4. + 11. * t,
                    1. + 2. * t,
                    rgb(0x7844cc).opacity(t).into(),
                ),
            }
        }
    }
}

enum Pattern {
    Dashes,
    Chase,
}
struct Travel {
    kind: Pattern,
    running: bool,
}
#[derive(Default)]
struct Clock {
    last: Option<Instant>,
    phase: f64,
}
const STEPS: u32 = 24;

fn chase_head(phase: f64) -> f64 {
    Easing::steps(STEPS, StepPosition::JumpEnd)
        .unwrap()
        .eval(phase)
}

impl BoxPainter for Travel {
    fn paint(&self, a: &PaintedBox, w: &mut Window, cx: &mut App) {
        let Some(id) = a.element_id else { return };
        let running = self.running && !cx.reduce_motion();
        let (count, period) = match self.kind {
            Pattern::Dashes => (20, 0.4),
            Pattern::Chase => (STEPS, 2.4),
        };
        let phase = w.with_element_state(id, |state: Option<Clock>, w| {
            let mut clock = state.unwrap_or_default();
            let now = Instant::now();
            if running {
                if let Some(last) = clock.last {
                    clock.phase =
                        (clock.phase + now.duration_since(last).as_secs_f64() / period).fract();
                }
                w.request_animation_frame();
            }
            clock.last = running.then_some(now);
            (clock.phase, clock)
        });
        // Fit a whole number of repeats to the measured outline to avoid a seam.
        let b = a.bounds.inset(px(1.5));
        if b.is_empty() {
            return;
        }
        let f = |p: Pixels| f64::from(f32::from(p));
        let rect = Rect::new(f(b.left()), f(b.top()), f(b.right()), f(b.bottom()));
        let path = rounded_rect_path(rect, (f(a.corner_radii.top_left) - 1.5).max(0.), 0.05);
        let outline = MeasuredPath::new(&path, 0.01).expect("finite lab outline");
        let pitch = outline.length() / f64::from(count);
        let paint = |w: &mut Window, effect: PathEffect, color: u32| {
            let pieces = outline.apply(&effect).expect("bounded lab pattern");
            if let Some(stroke) = stroke_path(&pieces, Affine::IDENTITY, 3.) {
                w.paint_path(stroke, rgb(color));
            }
        };
        match self.kind {
            Pattern::Dashes => {
                let dash = PathEffect::new()
                    .dash(&[pitch * 0.6, pitch * 0.4], -phase * pitch)
                    .unwrap();
                paint(w, dash, 0x087d83);
            }
            Pattern::Chase => {
                let base = PathEffect::new()
                    .dash(&[pitch * 0.74, pitch * 0.26], 0.)
                    .unwrap();
                paint(w, base, 0xd4ddeb);
                let n = f64::from(STEPS);
                let head = chase_head(phase);
                for (i, color) in [0x2546ca, 0x5576ec, 0x8ba5ff, 0xb5c6ff]
                    .into_iter()
                    .enumerate()
                {
                    let start = (head - i as f64 / n).rem_euclid(1.);
                    let piece = PathEffect::new().trim(start..start + 0.74 / n).unwrap();
                    paint(w, piece, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{STEPS, Tween, chase_head};
    use web_time::{Duration, Instant};
    use xgpui_curve::func::Easing;

    #[test]
    fn box_hook_transition_reverses_without_jumping_and_respects_reduced_motion() {
        let mut tween = Tween::default();
        let start = Instant::now();
        let mut at = |ms, on, reduced| {
            tween.value(
                start + Duration::from_millis(ms),
                on,
                200.,
                Easing::EASE_IN_OUT,
                reduced,
            )
        };
        assert_eq!(at(0, true, false), 0.);
        let mid = at(100, true, false);
        assert!((mid - 0.5).abs() < 0.001);
        assert_eq!(at(100, false, false), mid);
        assert_eq!(at(300, false, false), 0.);
        assert_eq!(at(310, true, true), 1.);
        assert!(tween.start.is_none());
    }

    #[test]
    fn box_hook_chase_holds_each_segment_until_the_next_step() {
        for i in 0..STEPS {
            let n = f64::from(STEPS);
            let start = f64::from(i) / n;
            assert_eq!(chase_head(start), start);
            assert_eq!(chase_head(start + 0.999 / n), start);
        }
    }

    #[cfg(all(debug_assertions, not(target_family = "wasm")))]
    #[gpui::test]
    fn box_hook_interactive_cards_respond_with_loops_paused(cx: &mut gpui::TestAppContext) {
        use crate::examples::{Examples, Mode};
        let (view, cx) = cx.add_window_view(|_, _| Examples::new(Mode::Borders));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        let pause = cx.debug_bounds("pause").unwrap().center();
        cx.simulate_click(pause, Default::default());
        cx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
            assert_eq!(w.simulate_next_frame(cx), 0);
            cx.set_reduce_motion(true);
        });
        let paths = |cx: &mut gpui::VisualTestContext| {
            cx.update(|w, cx| {
                w.draw(cx).clear(cx);
                w.rendered_scene().paths.len()
            })
        };
        let idle = paths(cx);
        let hover = cx.debug_bounds("highlight").unwrap().center();
        cx.simulate_mouse_move(hover, None, Default::default());
        assert_eq!(paths(cx), idle + 2);
        let frame = cx.debug_bounds("reveal").unwrap().center();
        cx.simulate_mouse_move(frame, None, Default::default());
        for expanded in [true, false] {
            cx.simulate_click(frame, Default::default());
            assert_eq!(paths(cx), idle + usize::from(expanded));
            cx.update(|_, cx| assert_eq!(view.read(cx).shadow.expanded, expanded));
        }
    }
}
