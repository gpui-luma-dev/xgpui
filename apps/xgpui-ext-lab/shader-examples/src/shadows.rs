use crate::examples::Examples;
use gpui::{prelude::*, *};
use xgpui_shader::{
    BorderLoop, BoxStyles,
    instanced::{AnimatedBorder, AnimatedBorderStyle, ShadowPainter, ShadowStop, ShadowStyle},
    painted,
};

#[derive(Clone)]
pub struct ShadowDemo {
    painter: ShadowPainter,
    border: AnimatedBorder,
    pub blur: f32,
    pub spread: f32,
    pub falloff: f32,
    pub offset: f32,
    pub gradient: bool,
    pub inset: bool,
    pub card_dim: bool,
    pub clicks: usize,
    pub(crate) expanded: bool,
    hold: bool,
    compare: bool,
}
impl ShadowDemo {
    pub fn new() -> Self {
        Self {
            border: AnimatedBorder::new().expect("border shader"),
            painter: ShadowPainter::new().expect("shadow shader"),
            blur: 24.,
            spread: 0.,
            falloff: 1.,
            offset: 12.,
            gradient: true,
            inset: false,
            card_dim: false,
            clicks: 0,
            expanded: false,
            hold: false,
            compare: false,
        }
    }
    pub fn borders(
        &self,
        opacity: f32,
        running: bool,
        cx: &mut Context<Examples>,
    ) -> impl IntoElement {
        let motion = BorderLoop::new(
            &self.border,
            AnimatedBorderStyle::default(),
            std::time::Duration::from_millis(2500),
        )
        .expect("valid period");
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .rounded(px(999.))
                .bg(rgb(0xffffff))
                .px_6()
                .py_3()
                .text_color(rgb(0x10151f))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0xf0f6ff)))
                .active(|s| s.bg(rgb(0xdceaff)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.shadow.clicks += 1;
                    cx.notify();
                }))
                .child(format!("Generate · {}", self.clicks))
        };
        let left = if self.compare {
            self.border_button(0.125, cx).into_any_element()
        } else {
            button("loop-a")
                .animated_border(motion.clone().paused(!running || self.hold))
                .into_any_element()
        };
        let right = if self.compare {
            button("frame").animated_border(self.border.layer(Default::default(), 0.125).unwrap())
        } else {
            button("loop-b").animated_border(motion.paused(!running))
        };
        let column = |title: &'static str, content: AnyElement| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(title)
                .child(content)
        };
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .rounded_md()
                .px_3()
                .py_2()
                .bg(rgb(0xe3ebf7))
                .cursor_pointer()
                .child(label)
        };
        let sweep = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(144.))
            .px_6()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0xdde4ef))
            .child(crate::borders::caption(
                "Continuous sweep",
                "Linear · 2.5 s per turn",
            ))
            .child(
                div()
                    .flex()
                    .gap_6()
                    .opacity(opacity)
                    .child(column(
                        if self.compare {
                            "Painted child"
                        } else {
                            "Independent A"
                        },
                        left,
                    ))
                    .child(column(
                        if self.compare {
                            "Direct border"
                        } else {
                            "Independent B"
                        },
                        right.into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_sm()
                    .items_center()
                    .child(
                        action(
                            "compare",
                            if self.compare {
                                "Return to motion"
                            } else {
                                "Compare fixed frames"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shadow.compare = !this.shadow.compare;
                            cx.notify();
                        })),
                    )
                    .when(!self.compare, |row| {
                        row.child(
                            action("hold", if self.hold { "Resume A" } else { "Pause A" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shadow.hold = !this.shadow.hold;
                                    cx.notify();
                                })),
                        )
                    }),
            );
        crate::borders::gallery(sweep, self.expanded, running, opacity, cx)
    }
    pub fn border_button(&self, phase: f32, cx: &Context<Examples>) -> impl IntoElement {
        div()
            .id("animated-generate")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.shadow.clicks += 1;
                cx.notify();
            }))
            .child(
                painted()
                    .rounded(px(999.))
                    .bg(rgb(0xffffff))
                    .animated_border(
                        self.border
                            .layer(AnimatedBorderStyle::default(), phase)
                            .expect("border frame"),
                    )
                    .px_6()
                    .py_3()
                    .text_color(rgb(0x10151f))
                    .child(format!("Generate · {}", self.clicks)),
            )
    }
    fn style(&self) -> ShadowStyle {
        ShadowStyle {
            stops: if self.gradient {
                vec![
                    ShadowStop::new(0., [0.98, 0.16, 0.45, 0.85]),
                    ShadowStop::new(0.35, [0.55, 0.25, 1., 0.8]),
                    ShadowStop::new(0.7, [0.05, 0.6, 1., 0.8]),
                    ShadowStop::new(1., [0.1, 0.85, 0.65, 0.75]),
                ]
            } else {
                vec![ShadowStop::new(0., [0., 0., 0., 0.6])]
            },
            angle: 90.,
            offset: point(px(self.offset * 0.35), px(self.offset)),
            blur_radius: px(self.blur),
            spread_radius: px(self.spread),
            falloff: self.falloff,
            inset: self.inset,
        }
    }
    /// Both cards are real styled elements; no canvas or manual shadow paint calls.
    pub fn render(&self, opacity: f32, cx: &mut Context<Examples>) -> Stateful<Div> {
        let native_color = if self.gradient {
            rgba(0x7160d9b3)
        } else {
            rgba(0x00000099)
        };
        let native = BoxShadow {
            color: native_color.into(),
            offset: point(px(self.offset * 0.35), px(self.offset)),
            blur_radius: px(self.blur),
            spread_radius: px(self.spread),
            inset: self.inset,
        };
        let layer = self
            .painter
            .layer(self.style())
            .expect("validated demo shadow style");
        let card_opacity = if self.card_dim { 0.5 } else { 1. };
        let label = format!("Child clicks: {}", self.clicks);
        let native_button = div()
            .id("native-shadow-child")
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0xdce5f5))
            .cursor_pointer()
            .child(label.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.shadow.clicks += 1;
                cx.notify();
            }));
        let helper_button = div()
            .id("helper-shadow-child")
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0xdce5f5))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.shadow.clicks += 1;
                cx.notify();
            }));
        let native_card = div()
            .w_full()
            .max_w(px(240.))
            .h(px(160.))
            .rounded(px(16.))
            .bg(rgb(0xf8fafd))
            .shadow(vec![native])
            .opacity(card_opacity)
            .overflow_hidden()
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .text_color(rgb(0x22304a))
            .child(div().child("Standard GPUI"))
            .child(div().text_sm().child("A normal styled div"))
            .child(native_button);
        let helper_card = painted()
            .w_full()
            .max_w(px(240.))
            .h(px(160.))
            .rounded(px(16.))
            .bg(rgb(0xf8fafd))
            .shadow_paint(layer)
            .opacity(card_opacity)
            .overflow_hidden()
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .text_color(rgb(0x22304a))
            .child(div().child("Extension helper"))
            .child(div().text_sm().child("painted().shadow_paint(layer)"))
            .child(helper_button);
        div()
            .id("shadow-helper-demo")
            .w_full()
            .flex_1()
            .min_h(px(180.))
            .overflow_hidden()
            .bg(rgb(0xe6ebf3))
            .opacity(opacity)
            .flex()
            .items_center()
            .child(
                div()
                    .w_1_2()
                    .px_8()
                    .flex()
                    .justify_center()
                    .child(native_card),
            )
            .child(
                div()
                    .w_1_2()
                    .px_8()
                    .flex()
                    .justify_center()
                    .child(helper_card),
            )
    }
}

#[cfg(all(test, debug_assertions, not(target_family = "wasm")))]
mod tests {
    use crate::examples::{Examples, Mode};
    use gpui::TestAppContext;

    #[gpui::test]
    fn box_hook_schedules_only_visible_loops_including_glow(cx: &mut TestAppContext) {
        use gpui::{prelude::*, *};
        use xgpui_shader::{BorderLoop, BoxStyles, instanced::AnimatedBorder};
        struct Probe(BorderLoop, f32, f32, f32);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .relative()
                    .size(px(50.))
                    .overflow_hidden()
                    .opacity(self.1)
                    .child(
                        div()
                            .id("loop")
                            .absolute()
                            .left(px(self.2))
                            .size(px(self.3))
                            .animated_border(self.0.clone()),
                    )
            }
        }
        let motion = BorderLoop::new(
            &AnimatedBorder::new().unwrap(),
            Default::default(),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        let (view, cx) = cx.add_window_view(|_, _| Probe(motion, 1., 0., 30.));
        cx.update(|w, cx| {
            for (opacity, left, side, expected) in [
                (1., 0., 30., 1),
                (0., 0., 30., 0),
                (1., 0., 0., 0),
                (1., 60., 30., 0),
                (1., 52., 30., 1),
                (1., 0., 30., 1),
            ] {
                view.update(cx, |v, _| (v.1, v.2, v.3) = (opacity, left, side));
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
                assert_eq!(
                    w.simulate_next_frame(cx),
                    expected,
                    "opacity={opacity}, left={left}, side={side}"
                );
                assert_eq!(w.rendered_scene().shader_draws.len(), expected);
            }
        });
    }

    #[gpui::test]
    fn box_hook_only_requests_frames_for_running_painters(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Examples::new(Mode::Borders));
        cx.update(|w, cx| {
            for (hold, reduced, expected) in [
                (false, false, 4),
                (true, false, 3),
                (true, true, 0),
                (true, false, 3),
            ] {
                cx.set_reduce_motion(reduced);
                view.update(cx, |v, _| v.shadow.hold = hold);
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
                assert_eq!(w.simulate_next_frame(cx), expected);
            }
        });
    }

    #[gpui::test]
    fn box_hook_buttons_and_fixed_frame_parity(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Examples::new(Mode::Borders));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        for id in ["loop-a", "hold", "loop-b", "compare"] {
            let pos = cx.debug_bounds(id).unwrap().center();
            cx.simulate_mouse_move(pos, None, Default::default());
            cx.simulate_click(pos, Default::default());
            cx.update(|w, cx| w.draw(cx).clear(cx));
        }
        cx.update(|w, cx| {
            let demo = &view.read(cx).shadow;
            assert_eq!(demo.clicks, 2);
            assert!(demo.hold && demo.compare);
            let draws = &w.rendered_scene().shader_draws;
            assert_eq!(draws.len(), 2);
            assert_eq!(draws[0].bounds.size, draws[1].bounds.size);
            assert_eq!(draws[0].data, draws[1].data);
        });
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod pixels {
    use gpui::{
        Context, HeadlessAppContext, NoopTextSystem, Window, div, prelude::*, px, rgb, size,
    };
    use std::sync::Arc;
    use xgpui_shader::{BoxStyles, instanced::AnimatedBorder, painted};

    struct Pair(AnimatedBorder);
    impl Render for Pair {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let frame = self.0.layer(Default::default(), 0.125).unwrap();
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_around()
                .bg(rgb(0x101622))
                .child(
                    painted()
                        .w(px(120.))
                        .h(px(48.))
                        .rounded(px(999.))
                        .bg(rgb(0xffffff))
                        .animated_border(frame.clone()),
                )
                .child(
                    div()
                        .id("direct")
                        .w(px(120.))
                        .h(px(48.))
                        .rounded(px(999.))
                        .bg(rgb(0xffffff))
                        .animated_border(frame),
                )
        }
    }
    #[test]
    fn box_hook_matches_painted_pixels_including_glow() {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let h = cx
            .open_window(size(px(320.), px(88.)), |_, cx| {
                cx.new(|_| Pair(AnimatedBorder::new().unwrap()))
            })
            .unwrap();
        cx.simulate_window_scale_factor_change(h.into(), 1.);
        cx.update_window(h.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let image = cx.capture_screenshot(h.into()).unwrap();
        assert!(image.get_pixel(80, 44).0[0] > 245);
        // At 1/8 turn, the blue peak travels half a quadrant from the
        // rightmost point. The pill centerline has radius 23 and a 72 px
        // straight. Polar angle would place the peak at x=103 instead.
        let peak = (80..=128)
            .max_by_key(|&x| {
                let [r, _, b, _] = image.get_pixel(x, 66).0;
                i16::from(b) - i16::from(r)
            })
            .unwrap();
        let expected = 80. + (36. + 23. * std::f32::consts::FRAC_PI_2) / 2.;
        assert!(
            (peak as f32 + 0.5 - expected).abs() < 2.,
            "peak at {peak}, expected {expected}"
        );
        let mut glow = false;
        for y in 0..88 {
            for x in 0..160 {
                let a = image.get_pixel(x, y).0;
                let b = image.get_pixel(x + 160, y).0;
                if !(20..68).contains(&y) || !(20..140).contains(&x) {
                    glow |= b[2] > 65;
                }
                assert!(
                    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2),
                    "({x},{y}) {a:?} vs {b:?}"
                );
            }
        }
        assert!(glow, "highlight must extend outside the face");
    }
}
