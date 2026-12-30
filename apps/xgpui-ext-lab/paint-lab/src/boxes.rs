//! Public API exercise for the box hook. The ring is local to this consumer.
use super::*;
use xgpui_shader::{BackdropBlur, BoxStyles};

struct Ring(u32, bool);
impl BoxPainter for Ring {
    fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
        let mut path = PathBuilder::stroke(px(2.));
        if self.1 {
            path = path.dash_array(&[px(6.), px(4.)]);
        }
        a.trace(px(5.), &mut path);
        if let Ok(path) = path.build() {
            w.paint_path(path, rgb(self.0));
        }
    }
}
fn spectrum() -> Arc<Gradient> {
    Arc::new(Gradient::linear(35., gradient_stops()).unwrap())
}
pub(super) struct Boxes {
    gradient: Arc<Gradient>,
    blur: BackdropBlur,
    clicks: usize,
    radius: f32,
    dim: bool,
    clip: bool,
}
impl Boxes {
    pub(super) fn new(_: &mut Context<Self>) -> Self {
        Self {
            gradient: spectrum(),
            blur: BackdropBlur::new(px(9.)).unwrap(),
            clicks: 0,
            radius: 16.,
            dim: false,
            clip: false,
        }
    }
}
impl Render for Boxes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tile = || {
            div()
                .w(px(220.))
                .h(px(94.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(self.radius))
                .bg(rgb(0x1e2b44))
                .text_color(rgb(0xf1f5ff))
                .shadow_md()
        };
        let row = || div().flex().items_center().gap_8();
        let action = |id: &'static str, label: String| {
            div()
                .id(id)
                .px_3()
                .py_2()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .bg(rgb(0x253655))
                .hover(|s| s.bg(rgb(0x324c78)))
                .child(label)
        };
        let gradient = self.gradient.clone();
        let interactive = tile()
            .id("state")
            .debug_selector(|| "box-state".into())
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .border_3()
            .border_paint(gradient.clone())
            .paint_above(vec![Ring(0x6b89bc, true).into()])
            .hover(|s| {
                s.border_paint(rgb(0x5ce5c0))
                    .paint_above(vec![Ring(0x5ce5c0, false).into()])
            })
            .focus(|s| s.paint_above(vec![Ring(0xffbc65, false).into()]))
            .active(|s| s.bg(rgb(0x435879)).paint_above(vec![]))
            .on_click(cx.listener(|this, _, _, cx| {
                this.clicks += 1;
                cx.notify();
            }))
            .child(format!("Click me  ·  {}", self.clicks));
        let glass = tile()
            .relative()
            .overflow_hidden()
            .background_paint(gradient.clone())
            .child(
                div()
                    .absolute()
                    .left(px(90.))
                    .top_0()
                    .w(px(12.))
                    .h_full()
                    .bg(rgb(0xffffff)),
            )
            .child(
                div()
                    .relative()
                    .rounded_lg()
                    .px_6()
                    .py_3()
                    .bg(rgba(0x07162d70))
                    .paint_behind(vec![self.blur.clone().into()])
                    .child("Backdrop blur"),
            );
        div()
            .id("box-lab")
            .size_full()
            .overflow_scroll()
            .bg(rgb(0x0e1628))
            .text_color(rgb(0xe4edff))
            .child(
                div()
                    .p_8()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_6()
                    .child(div().text_2xl().child("Box paints"))
                    .child(
                        row()
                            .child(
                                action("radius", format!("Radius  {} px", self.radius)).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.radius = match this.radius as u32 {
                                            16 => 47.,
                                            47 => 0.,
                                            _ => 16.,
                                        };
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                action(
                                    "opacity",
                                    if self.dim {
                                        "Opacity 45%"
                                    } else {
                                        "Opacity 100%"
                                    }
                                    .into(),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.dim = !this.dim;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                action(
                                    "clip",
                                    if self.clip {
                                        "Unclip ring"
                                    } else {
                                        "Clip ring"
                                    }
                                    .into(),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.clip = !this.clip;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_8()
                            .opacity(if self.dim { 0.45 } else { 1. })
                            .child(
                                row()
                                    .child(
                                        tile()
                                            .border_2()
                                            .border_color(rgb(0x6b89bc))
                                            .child("Native"),
                                    )
                                    .child(
                                        tile().background_paint(gradient.clone()).child(
                                            div()
                                                .bg(rgba(0x07162daa))
                                                .rounded_md()
                                                .p_2()
                                                .child("Gradient fill"),
                                        ),
                                    )
                                    .child(
                                        tile()
                                            .border_4()
                                            .border_paint(gradient.clone())
                                            .child("Gradient border"),
                                    ),
                            )
                            .child(
                                row()
                                    .child(
                                        tile()
                                            .paint_above(vec![Ring(0x8aaeff, true).into()])
                                            .child("Dashed outline"),
                                    )
                                    .child(glass)
                                    .child(
                                        tile()
                                            .border_l_8()
                                            .border_b_4()
                                            .border_paint(gradient.clone())
                                            .child("Unequal edges"),
                                    ),
                            )
                            .child(
                                row()
                                    .child(
                                        tile().child(
                                            div()
                                                .w(px(156.))
                                                .h(px(18.))
                                                .rounded_full()
                                                .background_paint(gradient.clone())
                                                .child(
                                                    div()
                                                        .size(px(18.))
                                                        .rounded_full()
                                                        .bg(rgb(0xffffff))
                                                        .paint_above(vec![
                                                            Ring(0xffffff, false).into(),
                                                        ]),
                                                ),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .when(self.clip, |s| s.overflow_hidden())
                                            .child(interactive),
                                    )
                                    .child(
                                        tile()
                                            .border_4()
                                            .border_paint(gradient)
                                            .paint_above(vec![Ring(0xffbc65, false).into()])
                                            .child("Border + ring"),
                                    ),
                            ),
                    )
                    .child("Hover, focus and press the center button in the last row.")
                    .child(div().text_sm().text_color(rgb(0xa6bbdb)).child(
                        "Hover replaces the dashed ring. Focus shows gold. Press clears the ring.",
                    )),
            )
    }
}

struct Grid(Option<Arc<Gradient>>);
impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x000000))
            .flex()
            .flex_wrap()
            .children((0..96).map(|_| {
                div()
                    .size(px(80.))
                    .rounded(px(16.))
                    .border_4()
                    .border_color(rgb(0xffffff))
                    .bg(rgb(0x202020))
                    .when_some(self.0.clone(), |d, g| d.border_paint(g))
            }))
    }
}
pub(super) fn bench(frames: usize, wgpu: bool) -> Result<()> {
    ensure!(frames > 0, "choose at least one frame");
    println!(
        "Style {} B, StyleRefinement {} B, BoxPaint {} B",
        size_of::<Style>(),
        size_of::<StyleRefinement>(),
        size_of::<BoxPaint>()
    );
    for custom in [false, true] {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            move || {
                if wgpu {
                    Ok(Some(Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)))
                } else {
                    gpui_platform::current_headless_renderer()
                }
            },
        );
        let h = cx.open_window(size(px(960.), px(640.)), |_, cx| {
            cx.new(|_| Grid(custom.then(spectrum)))
        })?;
        cx.simulate_window_scale_factor_change(h.into(), 1.);
        let ms = cx.update_window(h.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            let start = Instant::now();
            for _ in 0..frames {
                w.refresh();
                w.draw(cx).clear(cx);
            }
            start.elapsed().as_secs_f64() * 1000. / frames as f64
        })?;
        let shot = cx.capture_screenshot(h.into())?;
        let edge = shot.get_pixel(40, 2).0;
        ensure!(
            shot.get_pixel(0, 0).0[0] < 10 && shot.get_pixel(40, 40).0[0].abs_diff(32) < 3,
            "corner or center mismatch"
        );
        ensure!(
            if custom {
                edge[0].abs_diff(edge[1]).max(edge[1].abs_diff(edge[2])) > 15
            } else {
                edge[0] > 245
            },
            "unexpected border {edge:?}"
        );
        println!(
            "96 {} borders: {ms:.3} ms/frame recording",
            if custom { "gradient" } else { "native" }
        );
    }
    Ok(())
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::Boxes;
    use gpui::TestAppContext;

    #[gpui::test]
    fn box_hook_keeps_click_target_and_bounds(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| Boxes::new(cx));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = cx.debug_bounds("box-state").unwrap();
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.simulate_click(bounds.center(), Default::default());
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert_eq!(view.read(cx).clicks, 1);
            assert!(!w.rendered_scene().paths.is_empty());
        });
        assert_eq!(cx.debug_bounds("box-state"), Some(bounds));
    }
}
