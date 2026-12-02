//! ACES log encodings from `xgpui_color::log`: ACEScct and the 48-nit log2
//! shaper over the scene-linear exposure range, and the ACEScct toe around
//! zero. Hover either plot to read the encoded values and the round trip.
use super::{CurveLab, common::*};
use gpui::{prelude::*, *};
use xgpui_color::log::{ACESCCT_LINEAR_BREAK, Log2Shaper, acescct_decode, acescct_encode};
use xgpui_curve::geom::{Affine, BezPath, Point as KPoint};

const SHAPER: Log2Shaper = Log2Shaper::ACES_48_NITS;
const GREY: f64 = 0.18;
const CCT: u32 = 0x8fd3ff;
const LOG2: u32 = 0xf2a65a;

/// One plot: data ranges and how x maps to scene-linear.
#[derive(Clone, Copy)]
struct Plot {
    x: (f64, f64),
    y: (f64, f64),
    /// x is stops around middle grey, rather than linear.
    stops: bool,
}

const EXPOSURE: Plot = Plot {
    x: (-12., 12.),
    y: (-0.1, 1.6),
    stops: true,
};
const TOE: Plot = Plot {
    x: (-0.02, 0.03),
    y: (-0.15, 0.45),
    stops: false,
};

impl Plot {
    fn linear(self, x: f64) -> f64 {
        if self.stops { GREY * x.exp2() } else { x }
    }
    fn x_of(self, linear: f64) -> f64 {
        if self.stops {
            (linear / GREY).log2()
        } else {
            linear
        }
    }
    /// Data space to window pixels, y up.
    fn transform(self, bounds: Bounds<Pixels>) -> Affine {
        let (w, h) = (self.x.1 - self.x.0, self.y.1 - self.y.0);
        unit(bounds) * Affine::new([1. / w, 0., 0., -1. / h, -self.x.0 / w, self.y.1 / h])
    }
}

#[derive(Default)]
pub struct AcesLogPanel {
    /// Scene-linear value under the pointer.
    probe: Option<f64>,
    exposure_area: Option<Area>,
    toe_area: Option<Area>,
}

fn sampled(plot: Plot, f: impl Fn(f64) -> f64) -> BezPath {
    let mut path = BezPath::new();
    let n = 600;
    for i in 0..=n {
        let x = plot.x.0 + (plot.x.1 - plot.x.0) * i as f64 / n as f64;
        let p = KPoint::new(x, f(plot.linear(x)));
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path
}

fn paint(plot: Plot, probe: Option<f64>, bounds: Bounds<Pixels>, window: &mut Window) {
    let t = plot.transform(bounds);
    window.paint_quad(fill(bounds, rgb(0x0c1220)));
    let grid = hsla(0., 0., 1., 0.08);
    // Axis-aligned rules as quads: crisp, and cheaper than stroked paths.
    let rule = |window: &mut Window, a: KPoint, b: KPoint, color: Hsla, width: f32| {
        let (a, b) = (t * a, t * b);
        let half = f64::from(width) / 2.;
        let corners = (
            KPoint::new(a.x.min(b.x) - half, a.y.min(b.y) - half),
            KPoint::new(a.x.max(b.x) + half, a.y.max(b.y) + half),
        );
        window.paint_quad(fill(
            Bounds::from_corners(gp(corners.0), gp(corners.1)),
            color,
        ));
    };
    let vline = |window: &mut Window, x: f64, color: Hsla, width: f32| {
        rule(
            window,
            KPoint::new(x, plot.y.0),
            KPoint::new(x, plot.y.1),
            color,
            width,
        )
    };
    let hline = |window: &mut Window, y: f64, color: Hsla, width: f32| {
        rule(
            window,
            KPoint::new(plot.x.0, y),
            KPoint::new(plot.x.1, y),
            color,
            width,
        )
    };
    // Grid: every 2 stops or 0.01 linear; every 0.1 code value.
    let step = if plot.stops { 2. } else { 0.01 };
    let mut x = (plot.x.0 / step).ceil() * step;
    while x <= plot.x.1 + 1e-12 {
        vline(window, x, grid, 1.);
        x += step;
    }
    for i in -1..=16 {
        hline(window, i as f64 * 0.1, grid, 1.);
    }
    // Axes and landmarks.
    hline(window, 0., hsla(0., 0., 1., 0.35), 1.);
    hline(window, 1., hsla(0.08, 0.9, 0.6, 0.6), 1.);
    if plot.stops {
        vline(window, 0., hsla(0., 0., 1., 0.35), 1.);
        vline(window, plot.x_of(1.), hsla(0.08, 0.9, 0.6, 0.6), 1.);
    } else {
        // Negative scene-linear values: only the ACEScct toe keeps them.
        let (a, b) = (
            t * KPoint::new(plot.x.0, plot.y.1),
            t * KPoint::new(0., plot.y.0),
        );
        window.paint_quad(fill(
            Bounds::from_corners(gp(a), gp(b)),
            hsla(0.0, 0.7, 0.5, 0.16),
        ));
        vline(window, 0., hsla(0., 0., 1., 0.35), 1.);
    }
    vline(
        window,
        plot.x_of(ACESCCT_LINEAR_BREAK),
        hsla(0.55, 0.8, 0.7, 0.45),
        1.,
    );
    stroke(
        window,
        &sampled(plot, |v| SHAPER.encode(v)),
        t,
        2.,
        rgb(LOG2),
    );
    stroke(window, &sampled(plot, acescct_encode), t, 2., rgb(CCT));
    let break_point = KPoint::new(
        plot.x_of(ACESCCT_LINEAR_BREAK),
        acescct_encode(ACESCCT_LINEAR_BREAK),
    );
    handle(window, t * break_point, 3.5, rgb(CCT));
    if plot.stops {
        handle(
            window,
            t * KPoint::new(0., acescct_encode(GREY)),
            3.5,
            rgb(CCT),
        );
        handle(
            window,
            t * KPoint::new(0., SHAPER.encode(GREY)),
            3.5,
            rgb(LOG2),
        );
    }
    if let Some(linear) = probe {
        let x = plot.x_of(linear);
        if x.is_finite() && (plot.x.0..=plot.x.1).contains(&x) {
            vline(window, x, hsla(0., 0., 1., 0.6), 1.);
            dot(
                window,
                t * KPoint::new(x, acescct_encode(linear)),
                4.,
                rgb(0xffffff),
            );
            dot(
                window,
                t * KPoint::new(x, SHAPER.encode(linear)),
                4.,
                rgb(0xffffff),
            );
        }
    }
}

fn plot_view(
    id: &'static str,
    plot: Plot,
    area: Area,
    probe: Option<f64>,
    cx: &mut Context<CurveLab>,
) -> impl IntoElement {
    let hover_area = area.clone();
    div()
        .id(id)
        .w(px(520.))
        .h(px(320.))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            let t = plot.transform(hover_area.get());
            let at = to_model(t, e.position);
            this.aces_log.probe = Some(plot.linear(at.x.clamp(plot.x.0, plot.x.1)));
            cx.notify();
        }))
        .child(
            canvas(record(&area), move |bounds, _, window, _| {
                paint(plot, probe, bounds, window)
            })
            .size_full(),
        )
}

fn swatch(color: u32, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().w(px(14.)).h(px(3.)).bg(rgb(color)))
        .child(label)
}

fn readout(probe: Option<f64>) -> Div {
    let text = match probe {
        None => "Hover a plot to read values.".to_string(),
        Some(v) => {
            let cct = acescct_encode(v);
            let log2 = SHAPER.encode(v);
            let stops = if v > 0. {
                format!("{:+.2} stops", (v / GREY).log2())
            } else {
                "no stops: not positive".to_string()
            };
            format!(
                "linear {v:.6} ({stops})  ·  ACEScct {cct:.6} → back {:.6}  ·  log2 shaper {log2:.6} → back {:.6}",
                acescct_decode(cct),
                SHAPER.decode(log2),
            )
        }
    };
    div()
        .font_family("monospace")
        .text_color(rgb(0xdbe6f7))
        .child(text)
}

pub fn render(lab: &mut CurveLab, _window: &mut Window, cx: &mut Context<CurveLab>) -> AnyElement {
    let panel = &mut lab.aces_log;
    let exposure_area = panel.exposure_area.get_or_insert_with(area).clone();
    let toe_area = panel.toe_area.get_or_insert_with(area).clone();
    let probe = panel.probe;
    let legend = div()
        .flex()
        .gap_4()
        .text_color(rgb(0xb8c6de))
        .child(swatch(CCT, "ACEScct"))
        .child(swatch(LOG2, "Log2 shaper, 48 nits (0.18, ±6.5 stops)"))
        .child(swatch(0xf08a3c, "code value 1.0 / linear 1.0"))
        .child(swatch(0x7fd6e6, "ACEScct break, linear 2⁻⁷"));
    div()
        .id("aces-log-scroll")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .child(legend)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(
                    card("Encoded value vs exposure: −12 to +12 stops around 0.18, grid 2 stops")
                        .child(plot_view("aces-exposure", EXPOSURE, exposure_area, probe, cx))
                        .child(
                            div()
                                .w(px(520.))
                                .text_xs()
                                .text_color(rgb(0x9fb0cc))
                                .child("ACEScct is unclamped and passes 1.0 at linear 222.9 (+10.3 stops). The shaper clamps to 0 below −6.5 stops and is unclamped above +6.5."),
                        ),
                )
                .child(
                    card("Toe around zero: linear −0.02 to 0.03, grid 0.01")
                        .child(plot_view("aces-toe", TOE, toe_area, probe, cx))
                        .child(
                            div()
                                .w(px(520.))
                                .text_xs()
                                .text_color(rgb(0x9fb0cc))
                                .child("The red area is negative linear. ACEScct's straight toe carries it through and decodes back; the shaper maps it to 0."),
                        ),
                ),
        )
        .child(readout(probe))
        .into_any_element()
}
