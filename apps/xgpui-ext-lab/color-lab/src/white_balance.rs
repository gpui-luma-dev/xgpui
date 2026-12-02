//! White balance: CCT and Duv from `xgpui_color::cct` on the CIE 1931 xy
//! diagram, with the Planckian and daylight loci and the ACES AP0/AP1 gamuts.
//! Drag on either diagram, or use the sliders, to pick a white. Export an ICC
//! v4 profile of a working space at its own white or at the picked one.
use crate::icc_export::{self, ExportSpace};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
use xgpui_color::cct::{Cct, daylight_xy};
use xgpui_color::{ACES_AP0, ACES_AP1, BradfordAdaptation, RgbSpace, WhitePoint};

const SPECTRAL: &str = include_str!("../../extensions-web/assets/colorimetry/CIE_cc_1931_2deg.csv");
const PLANCK: u32 = 0xffd166;
const DAYLIGHT: u32 = 0x7dd3fc;
const AP0: u32 = 0xf472b6;
const AP1: u32 = 0xa78bfa;
const SRGB: u32 = 0x64748b;
const TICKS: [f64; 10] = [
    1000., 1500., 2000., 2500., 3000., 4000., 5000., 6500., 10000., 25000.,
];
/// The two views: the whole diagram, and a close-up of the loci.
const OVERVIEW: View = View {
    x: (-0.02, 0.78),
    y: (-0.1, 0.9),
};
const CLOSE_UP: View = View {
    x: (0.23, 0.6),
    y: (0.2, 0.5),
};

#[derive(Clone, Copy)]
struct View {
    x: (f64, f64),
    y: (f64, f64),
}

type Area = Rc<Cell<Bounds<Pixels>>>;

impl View {
    /// Uniform xy-to-pixel mapping centred in `bounds`.
    fn map(self, bounds: Bounds<Pixels>) -> impl Fn([f64; 2]) -> Point<Pixels> + Copy {
        let (w, h) = (self.x.1 - self.x.0, self.y.1 - self.y.0);
        let bw = f64::from(f32::from(bounds.size.width));
        let bh = f64::from(f32::from(bounds.size.height));
        let scale = (bw / w).min(bh / h);
        let left = f64::from(f32::from(bounds.left())) + (bw - w * scale) / 2.;
        let top = f64::from(f32::from(bounds.top())) + (bh - h * scale) / 2.;
        move |[x, y]| {
            point(
                px((left + (x - self.x.0) * scale) as f32),
                px((top + (self.y.1 - y) * scale) as f32),
            )
        }
    }
    fn unmap(self, bounds: Bounds<Pixels>, p: Point<Pixels>) -> [f64; 2] {
        let (w, h) = (self.x.1 - self.x.0, self.y.1 - self.y.0);
        let bw = f64::from(f32::from(bounds.size.width));
        let bh = f64::from(f32::from(bounds.size.height));
        let scale = (bw / w).min(bh / h);
        let left = f64::from(f32::from(bounds.left())) + (bw - w * scale) / 2.;
        let top = f64::from(f32::from(bounds.top())) + (bh - h * scale) / 2.;
        [
            self.x.0 + (f64::from(f32::from(p.x)) - left) / scale,
            self.y.1 - (f64::from(f32::from(p.y)) - top) / scale,
        ]
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Slider {
    Kelvin,
    Duv,
}

pub(crate) struct Lab {
    white: Cct,
    /// Snap to the daylight locus instead of Planckian + Duv (4000 K and up).
    daylight: bool,
    overview: Area,
    close_up: Area,
    kelvin_track: Area,
    duv_track: Area,
    dragging: Option<Slider>,
    /// Last pick that was outside the supported CCT/Duv range.
    rejected: bool,
    export_space: ExportSpace,
    /// Export at the picked white rather than the space's own.
    export_at_white: bool,
    /// Last save: the message, and whether it failed.
    export_status: Option<(String, bool)>,
}

const KELVIN_MIRED: (f64, f64) = (1e6 / 25000., 1e6 / 1000.);
const DUV_LIMIT: f64 = 0.03;

impl Lab {
    pub(crate) fn new() -> Self {
        let area = || Rc::new(Cell::new(Bounds::default()));
        Self {
            white: Cct::new(5500., 0.).unwrap(),
            daylight: false,
            overview: area(),
            close_up: area(),
            kelvin_track: area(),
            duv_track: area(),
            dragging: None,
            rejected: false,
            export_space: ExportSpace::Srgb,
            export_at_white: false,
            export_status: None,
        }
    }

    /// The current white's xy: daylight or Planckian + Duv.
    fn xy(&self) -> [f64; 2] {
        if self.daylight
            && let Ok(xy) = daylight_xy(self.white.kelvin())
        {
            return xy;
        }
        self.white.to_xy()
    }

    fn pick_xy(&mut self, [x, y]: [f64; 2]) {
        match Cct::from_xy(x, y) {
            Ok(white) => {
                self.white = white;
                self.daylight = false;
                self.rejected = false;
            }
            Err(_) => self.rejected = true,
        }
    }

    /// The picked white with the CCT and Duv that name it, for export.
    fn export_white(&self) -> Result<Option<(WhitePoint, f64, f64)>, String> {
        if !self.export_at_white {
            return Ok(None);
        }
        let [x, y] = self.xy();
        let white = WhitePoint::from_xy(x, y)
            .map_err(|_| "This white is outside the spectral locus.".to_string())?;
        let cct = Cct::from_xy(x, y).unwrap_or(self.white);
        Ok(Some((white, cct.kelvin(), cct.duv())))
    }

    fn save_icc(&mut self, cx: &mut Context<Self>) {
        let exported = self
            .export_white()
            .and_then(|white| icc_export::export(self.export_space, white, icc_export::utc_now()));
        let exported = match exported {
            Ok(exported) => exported,
            Err(error) => {
                self.export_status = Some((error, true));
                cx.notify();
                return;
            }
        };
        let directory = std::env::current_dir().unwrap_or_default();
        let picker = cx.prompt_for_new_path(&directory, Some(&exported.file_name));
        cx.spawn(async move |this, cx| {
            let status = match picker.await {
                Ok(Ok(Some(path))) => match std::fs::write(&path, &exported.bytes) {
                    Ok(()) => Some((
                        format!(
                            "Saved \"{}\", {} bytes, to {}",
                            exported.description,
                            exported.bytes.len(),
                            path.display()
                        ),
                        false,
                    )),
                    Err(error) => {
                        Some((format!("Could not write {}: {error}", path.display()), true))
                    }
                },
                Ok(Ok(None)) => None,
                Ok(Err(error)) => Some((format!("File picker failed: {error}"), true)),
                Err(_) => Some(("File picker closed unexpectedly.".to_string(), true)),
            };
            let _ = this.update(cx, |this, cx| {
                if status.is_some() {
                    this.export_status = status;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_panel(&self, cx: &mut Context<Self>) -> Div {
        // What Save would write now; encoding is cheap enough to do per frame.
        let preview = self
            .export_white()
            .and_then(|white| icc_export::export(self.export_space, white, [2026, 1, 1, 0, 0, 0]));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .text_color(rgb(0xb8c6de))
                    .child("Export an ICC v4 display profile"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(ExportSpace::ALL.into_iter().map(|space| {
                        button(space.label(), space == self.export_space).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.export_space = space;
                                cx.notify();
                            },
                        ))
                    }))
                    .child(
                        button("At this white", self.export_at_white).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.export_at_white = !this.export_at_white;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("Save .icc…", false)
                            .on_click(cx.listener(|this, _, _, cx| this.save_icc(cx))),
                    ),
            )
            .child(
                div()
                    .font_family("monospace")
                    .text_sm()
                    .child(match &preview {
                        Ok(p) => format!(
                            "{}: {} bytes; parses back within {:.1e} of the D65 matrix",
                            p.description,
                            p.bytes.len(),
                            p.matrix_error
                        ),
                        Err(error) => error.clone(),
                    }),
            )
            .when_some(self.export_status.clone(), |el, (message, failed)| {
                el.child(
                    div()
                        .text_sm()
                        .text_color(rgb(if failed { 0xfbbf24 } else { 0x86efac }))
                        .child(message),
                )
            })
    }

    fn set(&mut self, kelvin: f64, duv: f64) {
        let kelvin = kelvin.clamp(*Cct::KELVIN.start(), *Cct::KELVIN.end());
        let duv = duv.clamp(-Cct::MAX_DUV, Cct::MAX_DUV);
        self.white = Cct::new(kelvin, duv).unwrap();
        self.rejected = false;
    }

    fn slide(&mut self, slider: Slider, at: Point<Pixels>) {
        let track = match slider {
            Slider::Kelvin => self.kelvin_track.get(),
            Slider::Duv => self.duv_track.get(),
        };
        let width = f32::from(track.size.width).max(1.);
        let t = (f32::from(at.x - track.left()) / width).clamp(0., 1.) as f64;
        match slider {
            // Mired is closer to perceptually even than kelvin. Left is warm.
            Slider::Kelvin => {
                let mired = KELVIN_MIRED.1 + (KELVIN_MIRED.0 - KELVIN_MIRED.1) * t;
                self.set((1e6 / mired).round(), self.white.duv());
            }
            Slider::Duv => {
                let duv = -DUV_LIMIT + 2. * DUV_LIMIT * t;
                self.set(self.white.kelvin(), (duv * 10000.).round() / 10000.);
            }
        }
    }

    fn diagram(&self, view: View, area: &Area, close: bool, cx: &mut Context<Self>) -> AnyElement {
        let record = area.clone();
        let pick = area.clone();
        let drag = area.clone();
        let white = self.xy();
        // The marker is on the daylight locus only when that exists here.
        let daylight = self.daylight && daylight_xy(self.white.kelvin()).is_ok();
        div()
            .id(if close { "wb-close-up" } else { "wb-overview" })
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.pick_xy(view.unmap(pick.get(), e.position));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) && this.dragging.is_none() {
                    this.pick_xy(view.unmap(drag.get(), e.position));
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| record.set(bounds),
                    move |bounds, _, window, cx| {
                        paint(view, close, white, daylight, bounds, window, cx)
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn slider(
        &self,
        slider: Slider,
        label: String,
        t: f64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let track = match slider {
            Slider::Kelvin => self.kelvin_track.clone(),
            Slider::Duv => self.duv_track.clone(),
        };
        let gradient = match slider {
            Slider::Kelvin => [rgb(0xff8a3d), rgb(0xa7c7ff)],
            Slider::Duv => [rgb(0xd16bd6), rgb(0x7bd67b)],
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().w(px(170.)).child(label))
            .child(
                div()
                    .id(match slider {
                        Slider::Kelvin => "wb-kelvin",
                        Slider::Duv => "wb-duv",
                    })
                    .w(px(360.))
                    .h(px(22.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.dragging = Some(slider);
                            this.slide(slider, e.position);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                        if this.dragging == Some(slider) {
                            if e.pressed_button == Some(MouseButton::Left) {
                                this.slide(slider, e.position);
                            } else {
                                this.dragging = None;
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.dragging = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| track.set(bounds),
                            move |bounds, _, window, _| {
                                let bar = Bounds::new(
                                    point(bounds.left(), bounds.top() + px(8.)),
                                    size(bounds.size.width, px(6.)),
                                );
                                window.paint_quad(
                                    fill(
                                        bar,
                                        linear_gradient(
                                            90.,
                                            linear_color_stop(gradient[0], 0.),
                                            linear_color_stop(gradient[1], 1.),
                                        ),
                                    )
                                    .corner_radii(px(3.)),
                                );
                                let x = bounds.left() + bounds.size.width * t.clamp(0., 1.) as f32;
                                window.paint_quad(
                                    fill(
                                        Bounds::centered_at(
                                            point(x, bounds.center().y),
                                            size(px(12.), px(20.)),
                                        ),
                                        rgb(0xf1f5f9),
                                    )
                                    .corner_radii(px(3.)),
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

fn button(label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(label.to_string()))
        .cursor_pointer()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(if active { 0x334155 } else { 0x1e293b }))
        .hover(|s| s.bg(rgb(0x3b4a63)))
        .child(label.to_string())
}

fn polyline(
    window: &mut Window,
    points: impl IntoIterator<Item = Point<Pixels>>,
    close: bool,
    width: f32,
    color: Rgba,
) {
    let mut path = PathBuilder::stroke(px(width));
    for (i, p) in points.into_iter().enumerate() {
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if close {
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn marker(window: &mut Window, p: Point<Pixels>, radius: f32, color: Rgba) {
    let r = px(radius);
    window.paint_quad(
        fill(
            Bounds::centered_at(p, size(r * 2. + px(3.), r * 2. + px(3.))),
            rgb(0x0b1220),
        )
        .corner_radii(r + px(1.5)),
    );
    window.paint_quad(fill(Bounds::centered_at(p, size(r * 2., r * 2.)), color).corner_radii(r));
}

/// Planckian locus sampled evenly in mired.
fn planckian(duv: f64) -> impl Iterator<Item = [f64; 2]> {
    (0..=240).map(move |i| {
        let mired = KELVIN_MIRED.1 + (KELVIN_MIRED.0 - KELVIN_MIRED.1) * i as f64 / 240.;
        Cct::new(1e6 / mired, duv).unwrap().to_xy()
    })
}

fn paint(
    view: View,
    close: bool,
    white: [f64; 2],
    daylight: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    window.paint_quad(fill(bounds, rgb(0x0b1220)));
    let pos = view.map(bounds);
    // Clip to the plotted range, not the whole canvas.
    let plot = Bounds::from_corners(pos([view.x.0, view.y.1]), pos([view.x.1, view.y.0]));
    window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
        // Grid every 0.1 (overview) or 0.02 (close-up).
        let step = if close { 0.02 } else { 0.1 };
        let mut g = (view.x.0 / step).ceil() * step;
        while g <= view.x.1 {
            polyline(
                window,
                [pos([g, view.y.0]), pos([g, view.y.1])],
                false,
                1.,
                rgb(0x1e293b),
            );
            g += step;
        }
        let mut g = (view.y.0 / step).ceil() * step;
        while g <= view.y.1 {
            polyline(
                window,
                [pos([view.x.0, g]), pos([view.x.1, g])],
                false,
                1.,
                rgb(0x1e293b),
            );
            g += step;
        }
        let spectral = SPECTRAL.lines().map(|line| {
            let v: Vec<f64> = line.split(',').map(|s| s.parse().unwrap()).collect();
            let sum = v[1] + v[2] + v[3];
            pos([v[1] / sum, v[2] / sum])
        });
        polyline(window, spectral, true, 1.5, rgb(0x8b97aa));
        let srgb = [[0.64, 0.33], [0.3, 0.6], [0.15, 0.06]];
        for (primaries, color, width) in
            [(srgb, SRGB, 1.5), (ACES_AP1, AP1, 2.), (ACES_AP0, AP0, 2.)]
        {
            polyline(window, primaries.map(pos), true, width, rgb(color));
        }
        // Lines of constant Duv either side of the locus.
        let offsets: &[f64] = if close {
            &[-0.02, -0.01, 0.01, 0.02]
        } else {
            &[]
        };
        for &duv in offsets {
            polyline(window, planckian(duv).map(pos), false, 1., rgba(0xffd16640));
        }
        polyline(window, planckian(0.).map(pos), false, 2., rgb(PLANCK));
        let daylight_locus = (0..=120).map(|i| {
            let mired = 1e6 / 25000. + (1e6 / 4000. - 1e6 / 25000.) * i as f64 / 120.;
            pos(daylight_xy(1e6 / mired).unwrap())
        });
        polyline(window, daylight_locus, false, 2., rgb(DAYLIGHT));
        if close {
            // Isotemperature ticks across the locus, labelled below it.
            for kelvin in TICKS {
                let ends = [-0.012, 0.012].map(|duv| pos(Cct::new(kelvin, duv).unwrap().to_xy()));
                polyline(window, ends, false, 1.5, rgba(0xffd166b0));
                let at = pos(Cct::new(kelvin, -0.015).unwrap().to_xy());
                label(window, cx, format!("{kelvin:.0} K"), at);
            }
        }
        for (white, color) in [
            (WhitePoint::D65, 0xffffff),
            (WhitePoint::D50, 0xcbd5e1),
            (WhitePoint::ACES, AP0),
        ] {
            marker(window, pos(white.xy()), 3., rgb(color));
        }
        let p = pos(white);
        let r = px(if close { 9. } else { 6. });
        polyline(
            window,
            [p - point(r, px(0.)), p + point(r, px(0.))],
            false,
            2.,
            rgb(0xffffff),
        );
        polyline(
            window,
            [p - point(px(0.), r), p + point(px(0.), r)],
            false,
            2.,
            rgb(0xffffff),
        );
        marker(
            window,
            p,
            3.5,
            rgb(if daylight { DAYLIGHT } else { PLANCK }),
        );
    });
}

/// Small text centred on `at`, on a dark plate.
fn label(window: &mut Window, cx: &mut App, text: String, at: Point<Pixels>) {
    let mut style = window.text_style();
    style.color = rgb(0xffd166).into();
    let line = window.text_system().shape_line(
        text.clone().into(),
        px(11.),
        &[style.to_run(text.len())],
        None,
    );
    let origin = at - point(line.width / 2., px(7.));
    window.paint_quad(
        fill(
            Bounds::new(
                origin - point(px(2.), px(0.)),
                size(line.width + px(4.), px(14.)),
            ),
            rgba(0x0b1220d0),
        )
        .corner_radii(px(2.)),
    );
    let _ = line.paint(origin, px(14.), TextAlign::Left, None, window, cx);
}

fn legend(color: u32, label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().w(px(14.)).h(px(3.)).bg(rgb(color)))
        .child(label.to_string())
}

/// The light's own color on an sRGB display: its xy at the brightest
/// in-gamut luminance, not adapted.
fn light_color(xy: [f64; 2]) -> Option<Rgba> {
    let [x, y] = xy;
    let xyz = [x / y, 1., (1. - x - y) / y];
    let linear = xgpui_color::XyzD65::new(xyz)
        .ok()?
        .to_linear(RgbSpace::Srgb)
        .ok()?
        .components()
        .map(|v| v.max(0.));
    let peak = linear.into_iter().fold(0., f64::max);
    if peak <= 0. {
        return None;
    }
    let encoded = xgpui_color::LinearRgb::new(RgbSpace::Srgb, linear.map(|v| v / peak))
        .ok()?
        .encode()
        .ok()?
        .components();
    let [r, g, b] = encoded.map(|v| v as f32);
    Some(Rgba { r, g, b, a: 1. })
}

impl Render for Lab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let xy = self.xy();
        let kelvin = self.white.kelvin();
        let duv = self.white.duv();
        let daylight = daylight_xy(kelvin).ok();
        let white = WhitePoint::from_xy(xy[0], xy[1]);
        let adaptation = white
            .ok()
            .map(|w| BradfordAdaptation::new(w, WhitePoint::D65).matrix());
        let mired_t = (KELVIN_MIRED.1 - 1e6 / kelvin) / (KELVIN_MIRED.1 - KELVIN_MIRED.0);
        let duv_t = (duv + DUV_LIMIT) / (2. * DUV_LIMIT);
        let presets: [(&str, f64, f64); 6] = [
            ("Tungsten 2856 K (A)", 2856., 0.),
            ("3200 K", 3200., 0.),
            ("5600 K", 5600., 0.),
            ("D50", 0., 0.),
            ("D65", 0., 0.),
            ("ACES white", 0., 0.),
        ];
        let controls = div()
            .w(px(560.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.slider(
                Slider::Kelvin,
                format!("Temperature {kelvin:.0} K"),
                mired_t,
                cx,
            ))
            .child(self.slider(Slider::Duv, format!("Duv {duv:+.4}"), duv_t, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(presets.into_iter().map(|(label, k, d)| {
                        button(label, false).on_click(cx.listener(move |this, _, _, cx| {
                            let named = match label {
                                "D50" => Some(WhitePoint::D50),
                                "D65" => Some(WhitePoint::D65),
                                "ACES white" => Some(WhitePoint::ACES),
                                _ => None,
                            };
                            match named {
                                Some(white) => this.pick_xy(white.xy()),
                                None => {
                                    this.daylight = false;
                                    this.set(k, d);
                                }
                            }
                            cx.notify();
                        }))
                    }))
                    .child(
                        button("Daylight locus", self.daylight).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.daylight = !this.daylight;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(self.export_panel(cx));
        let swatch = light_color(xy);
        let readout = div()
            .flex()
            .flex_col()
            .gap_1()
            .font_family("monospace")
            .text_sm()
            .child(format!("xy ({:.5}, {:.5})", xy[0], xy[1]))
            .child(match (self.daylight, daylight) {
                (true, Some(point)) => match Cct::from_xy(point[0], point[1]) {
                    Ok(own) => format!(
                        "daylight at {kelvin:.0} K: CCT {:.1} K, Duv {:+.5}",
                        own.kelvin(),
                        own.duv()
                    ),
                    Err(_) => format!("daylight at {kelvin:.0} K"),
                },
                (true, None) => {
                    format!("CCT {kelvin:.1} K, Duv {duv:+.5}")
                }
                _ => format!("CCT {kelvin:.1} K, Duv {duv:+.5}"),
            })
            .child(match daylight {
                Some([x, y]) => format!("daylight xy at {kelvin:.0} K: ({x:.5}, {y:.5})"),
                None => "no daylight locus below 4000 K".to_string(),
            })
            .when(self.rejected, |el| {
                el.child(
                    div()
                        .text_color(rgb(0xfbbf24))
                        .child("That point is outside 1000–25000 K or |Duv| ≤ 0.05."),
                )
            })
            .children(match adaptation {
                Some(m) => std::iter::once("Bradford adaptation to D65:".to_string())
                    .chain(
                        m.iter()
                            .map(|r| format!("  [{:+.5} {:+.5} {:+.5}]", r[0], r[1], r[2])),
                    )
                    .collect::<Vec<_>>(),
                None => vec!["No valid white point here (outside the spectral locus).".to_string()],
            });
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_4()
            .text_color(rgb(0xb8c6de))
            .child(legend(
                PLANCK,
                "Planckian locus, ±0.01/±0.02 Duv, isotemperature ticks",
            ))
            .child(legend(DAYLIGHT, "CIE daylight locus, 4000–25000 K"))
            .child(legend(AP0, "ACES AP0 (and the ACES white)"))
            .child(legend(AP1, "ACES AP1"))
            .child(legend(SRGB, "sRGB"))
            .child(legend(0xffffff, "D65 · grey: D50"));
        div()
            .id("white-balance")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xl().child("White balance · CCT and Duv"))
            .child(div().text_color(rgb(0x94a3b8)).child(
                "Drag on either diagram to pick a white; it snaps to the nearest CCT and Duv. The sliders move along the Planckian locus and across it.",
            ))
            .child(legend)
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(420.))
                            .h(px(500.))
                            .child(self.diagram(OVERVIEW, &self.overview.clone(), false, cx)),
                    )
                    .child(
                        div()
                            .w(px(560.))
                            .h(px(500.))
                            .child(self.diagram(CLOSE_UP, &self.close_up.clone(), true, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_6()
                    .child(controls)
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .w(px(72.))
                                            .h(px(72.))
                                            .rounded_md()
                                            .border_1()
                                            .border_color(rgb(0x334155))
                                            .when_some(swatch, |el, c| el.bg(c)),
                                    )
                                    .child(div().text_xs().text_color(rgb(0x94a3b8)).child("the light, unadapted")),
                            )
                            .child(readout),
                    ),
            )
    }
}
