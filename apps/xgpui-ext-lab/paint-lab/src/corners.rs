//! Interactive comparison shared by Paint Lab and extensions-web.
use gpui::{prelude::*, *};
use std::sync::Arc;
use xgpui_curve::{
    geom::{self, Affine, Rect},
    gpui_paint,
    shape::Squircle,
};
use xgpui_shader::{Brush, BrushStop, painted};

pub struct CornersLab {
    radius: f32,
    smoothing: f32,
    width: f32,
    tracks: [Bounds<Pixels>; 3],
    dragging: Option<usize>,
    overlay: bool,
    mixed: bool,
    dashed: bool,
    brush: Brush,
    #[cfg(target_family = "wasm")]
    photo: Option<Arc<dyn CustomContent>>,
    #[cfg(not(target_family = "wasm"))]
    photo: Option<Arc<xgpui_media::MediaImage>>,
    #[cfg(not(target_family = "wasm"))]
    job: xgpui_media::ImageJob,
}

const ACCENT: u32 = 0x7af1cf;
const MUTED: u32 = 0xa5b1c5;
const MAX: [f32; 3] = [160., 1., 24.];

impl CornersLab {
    pub fn new() -> Self {
        Self {
            radius: 64.,
            smoothing: 0.6,
            width: 3.,
            tracks: Default::default(),
            dragging: None,
            overlay: true,
            mixed: false,
            dashed: false,
            brush: Brush::linear(
                145.,
                vec![
                    BrushStop::new(0., [0.36, 0.88, 0.86, 1.]),
                    BrushStop::new(0.52, [0.22, 0.44, 0.86, 1.]),
                    BrushStop::new(1., [0.37, 0.2, 0.68, 1.]),
                ],
            )
            .unwrap(),
            #[cfg(not(target_family = "wasm"))]
            job: xgpui_media::MediaLoader::default()
                .load(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("extensions-web/assets/italy/Italy-sRGB.jpg"),
                )
                .expect("photo job"),
            #[cfg(not(target_family = "wasm"))]
            photo: None,
            #[cfg(target_family = "wasm")]
            photo: Some(crate::media::corner_photo().expect("photo fixture")),
        }
    }

    fn scrub(&mut self, i: usize, x: Pixels) {
        let track = self.tracks[i];
        if track.size.width <= px(0.) {
            return;
        }
        let fraction = ((x - track.left()) / track.size.width).clamp(0., 1.);
        match i {
            0 => self.radius = (fraction * MAX[i]).round(),
            1 => self.smoothing = (fraction * 100.).round() / 100.,
            _ => self.width = (fraction * MAX[i]).round(),
        }
    }

    fn slider(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let value = [self.radius, self.smoothing, self.width][i];
        let fraction = value / MAX[i];
        let label = ["Radius", "Smoothing", "Border"][i];
        let entity = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap_1()
            .child(div().flex().justify_between().text_sm().child(label).child(
                div().text_color(rgb(ACCENT)).child(if i == 1 {
                    format!("{value:.2}")
                } else {
                    format!("{value:.0} px")
                }),
            ))
            .child(
                div()
                    .id(("track", i))
                    .relative()
                    .h(px(28.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.dragging = Some(i);
                            this.scrub(i, event.position.x);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(12.))
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(0x344058)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(12.))
                            .w(relative(fraction))
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(ACCENT)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(7.))
                            .left(relative(fraction))
                            .ml(px(-7.))
                            .size(px(14.))
                            .rounded_full()
                            .bg(white()),
                    )
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                let _ = entity.update(cx, |this, _| this.tracks[i] = bounds);
                            },
                            |_, _, _, _| (),
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
    }

    fn sample(&self, s: f32, reference: bool) -> impl IntoElement {
        let r = self.radius;
        let mixed = self.mixed;
        let label = if reference { "Circular" } else { "Continuous" };
        let mut card = painted()
            .relative()
            .w(px(308.))
            .h(px(260.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(r))
            .corner_smoothing(s)
            .bg_brush(self.brush.clone())
            .border(px(self.width))
            .border_color(rgba(0xe3f7ffcf))
            .shadow(vec![
                BoxShadow::new(px(0.), px(12.), rgba(0x000416aa).into()).blur_radius(px(14.)),
                BoxShadow::new(px(0.), px(-6.), rgba(0x160d6955).into())
                    .blur_radius(px(12.))
                    .inset(),
            ]);
        if mixed {
            card = card.rounded_tr(px(0.)).rounded_bl(px(r * 0.35));
        }
        if self.dashed {
            card = card.border_dashed();
        }
        let overlay = self.overlay;
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(div().text_sm().text_color(rgb(MUTED)).child(label))
            .child(
                div()
                    .relative()
                    .child(
                        card.child(
                            div()
                                .text_size(px(42.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{s:.2}")),
                        ),
                    )
                    .when(overlay, |d| {
                        d.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| {
                                    draw_reference(bounds, r, mixed, s, window);
                                },
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                    }),
            )
    }
}

fn draw_reference(
    bounds: Bounds<Pixels>,
    r: f32,
    mixed: bool,
    smoothing: f32,
    window: &mut Window,
) {
    let f = |p: Pixels| f32::from(p) as f64;
    let rect = Rect::new(
        f(bounds.left()),
        f(bounds.top()),
        f(bounds.right()),
        f(bounds.bottom()),
    );
    let radii = if mixed { [r, 0., r, r * 0.35] } else { [r; 4] };
    let path = Squircle::with_radii(rect, radii.map(f64::from), smoothing.into())
        .unwrap()
        .to_path(0.0001);
    let mut comb = PathBuilder::stroke(px(0.8));
    let pt = |p: geom::Point| point(px(p.x as f32), px(p.y as f32));
    for seg in path.segments() {
        let steps = (seg.eval(0.).distance(seg.eval(1.)) / 4.).ceil() as usize;
        for i in 0..steps {
            let t = i as f64 / steps as f64;
            let Some(tangent) = geom::tangent(seg, t) else {
                continue;
            };
            let len = (geom::curvature(seg, t).abs() * r as f64 * 14.).min(24.);
            if len < 0.1 {
                continue;
            }
            let p = seg.eval(t);
            comb.move_to(pt(p));
            comb.line_to(pt(p + geom::Vec2::new(tangent.y, -tangent.x) * len));
        }
    }
    if let Ok(lines) = comb.build() {
        window.paint_path(lines, rgba(0xffc77eb0));
    }
    if let Some(edge) = gpui_paint::stroke_path(&path, Affine::IDENTITY, 1.) {
        window.paint_path(edge, rgb(0xffce88));
    }
}

impl Render for CornersLab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(not(target_family = "wasm"))]
        if self.photo.is_none() {
            if let Some(photo) = self.job.try_take() {
                self.photo = Some(Arc::new(photo));
            } else if matches!(self.job.status(), xgpui_media::LoadStatus::Loading) {
                window.request_animation_frame();
            }
        }
        #[cfg(not(target_family = "wasm"))]
        if self.photo.as_ref().is_some_and(|p| {
            !matches!(
                p.upload_status(),
                xgpui_media::UploadStatus::Ready | xgpui_media::UploadStatus::Failed(_)
            )
        }) {
            window.request_animation_frame();
        }
        let radius = px(self.radius * 0.55);
        let s = self.smoothing;
        let tile = || {
            painted()
                .w(px(168.))
                .h(px(112.))
                .rounded(radius)
                .corner_smoothing(s)
        };
        let mut photo = tile();
        if let Some(content) = self.photo.clone() {
            photo = photo.bg_paint(content);
        }
        let mut actions = div().flex().gap_2();
        for (i, (label, active)) in [
            ("Reference & comb", self.overlay),
            ("Mixed radii", self.mixed),
            ("Dashes", self.dashed),
            ("Reset", false),
        ]
        .into_iter()
        .enumerate()
        {
            actions = actions.child(
                div()
                    .id(("toggle", i))
                    .role(Role::Button)
                    .aria_label(label)
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .bg(rgb(if active { 0x22524f } else { 0x243049 }))
                    .hover(|d| d.bg(rgb(0x38526b)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match i {
                            0 => this.overlay = !this.overlay,
                            1 => this.mixed = !this.mixed,
                            2 => this.dashed = !this.dashed,
                            _ => {
                                this.radius = 64.;
                                this.smoothing = 0.6;
                                this.width = 3.;
                                this.mixed = false;
                                this.dashed = false;
                                this.overlay = true;
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        let budget = 130.;
        let reach = (self.radius * (1. + s)).min(budget);
        let effective = if self.radius == 0. {
            0.
        } else {
            (reach / self.radius - 1.).max(0.)
        };
        #[cfg(target_family = "wasm")]
        let _ = window;
        let samples = [
            ("Solid fill", tile().bg(rgb(0x63d6ba))),
            (
                "Unequal border",
                tile().border_2().border_b_8().border_color(rgb(0xa599ff)),
            ),
            (
                "Dashed border",
                tile()
                    .border_2()
                    .border_dashed()
                    .border_color(rgb(0xf9ba72)),
            ),
            ("Media image", photo),
        ]
        .into_iter()
        .map(|(name, sample)| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(sample)
                .child(div().text_sm().text_color(rgb(MUTED)).child(name))
        });
        let header = div()
            .flex()
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Corner smoothing"),
            )
            .child(actions);
        let metrics = format!(
            "Top left    /    Reach {reach:.1} px    /    Effective smoothing {effective:.2}    /    Half-edge limit 130 px"
        );
        let hint =
            "The amber outline follows the CPU reference. Longer ticks indicate greater curvature.";
        let controls = div()
            .flex()
            .gap_8()
            .px_2()
            .children((0..3).map(|i| self.slider(i, cx)));
        let comparison = div()
            .flex()
            .justify_center()
            .gap(px(80.))
            .py_4()
            .child(self.sample(0., true))
            .child(self.sample(s, false));
        let content = div()
            .w(px(848.))
            .mx_auto()
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(header)
            .child(controls)
            .child(comparison)
            .child(
                div()
                    .text_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(metrics),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt_4()
                    .border_t_1()
                    .border_color(rgb(0x30415a))
                    .children(samples),
            )
            .child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(rgb(0xffce88))
                    .child(hint),
            );
        div()
            .id("corner-lab")
            .size_full()
            .overflow_scroll()
            .bg(rgb(0x101828))
            .text_color(rgb(0xf2f5ff))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(i) = this.dragging {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.scrub(i, event.position.x);
                    } else {
                        this.dragging = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = None),
            )
            .child(content)
    }
}
