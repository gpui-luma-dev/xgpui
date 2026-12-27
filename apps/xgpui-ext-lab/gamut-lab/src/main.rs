//! Wide SDR content surfaces and native sRGB controls.
use xgpui_ext_lab::{LabApp, LabWindowTitle};
use anyhow::{Result, ensure};
use clap::Parser;
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc, sync::Arc};
use xgpui_shader::{SolidColor, painted};
mod checks;
use xgpui_gamut::{
    WideColor,
    color::{ColorInterpolation, GamutMapping, LinearRgb, LinearRgba, RgbSpace},
    instanced::{WideGradient, WidePainter},
};

#[derive(Parser)]
#[command(about = "Wide-surface / sRGB-control compositing lab (Metal / Direct3D 11 / Wayland)")]
struct Options {
    #[arg(long)]
    headless: bool,
    /// Draw wide surfaces through the shared main-pass shader instead of textures.
    #[arg(long)]
    instanced: bool,
    /// Use two-stop OkLab gradients on the instanced path.
    #[arg(long, requires = "instanced")]
    gradient: bool,
    /// Start in a transparent window and cycle the platform's window backgrounds.
    #[arg(long, conflicts_with = "headless")]
    backgrounds: bool,
    /// Run the unchanged native sRGB renderer and sRGB paint producers.
    #[arg(long)]
    sdr: bool,
    /// Explicit clipped sRGB preview, not a wide-gamut export.
    #[arg(long, requires = "headless")]
    png: Option<std::path::PathBuf>,
    #[arg(long, default_value_t = 60)]
    frames: usize,
    /// Capture the actual control UI as an explicit clipped sRGB preview.
    #[arg(long, conflicts_with = "headless")]
    ui_png: Option<std::path::PathBuf>,
}
struct Lab {
    wide: bool,
    notice: Option<String>,
    overlay: bool,
    opacity: f32,
    dark: bool,
    reverse: bool,
    painter: Option<WidePainter>,
    gradient: bool,
    /// The window background being shown, in the `--backgrounds` view only.
    background: Option<WindowBackgroundAppearance>,
}
/// The next background this platform can draw.
fn next_background(background: WindowBackgroundAppearance) -> WindowBackgroundAppearance {
    use WindowBackgroundAppearance::*;
    match background {
        Opaque => Transparent,
        Transparent => Blurred,
        Blurred if cfg!(target_os = "windows") => MicaBackdrop,
        MicaBackdrop => MicaAltBackdrop,
        _ => Opaque,
    }
}
impl Lab {
    fn source(&self, color: [f64; 4]) -> Arc<dyn CustomContent> {
        if self.wide {
            Arc::new(WideColor::linear_p3(color.map(|v| v as f32)).unwrap())
        } else {
            Arc::new(SolidColor::new(color.map(|v| v as f32)).unwrap())
        }
    }
    fn surface(&self, x: f32, y: f32, w: f32, h: f32, color: [f64; 4]) -> AnyElement {
        if self.wide
            && let Some(painter) = self.painter.clone() {
                let gradient = if self.gradient {
                    let first = LinearRgba::new(
                        LinearRgb::new(RgbSpace::DisplayP3, [color[0], color[1], color[2]])
                            .unwrap(),
                        color[3],
                    )
                    .unwrap();
                    let second = LinearRgba::new(
                        LinearRgb::new(RgbSpace::DisplayP3, [color[2], color[0], color[1]])
                            .unwrap(),
                        color[3],
                    )
                    .unwrap();
                    Some(
                        WideGradient::linear(
                            [0., 0.],
                            [1., 0.],
                            [first, second],
                            ColorInterpolation::Oklab,
                            GamutMapping::ReduceChroma,
                        )
                        .unwrap(),
                    )
                } else {
                    None
                };
                let solid = WideColor::linear_p3(color.map(|v| v as f32)).unwrap();
                return div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .opacity(self.opacity)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let result = if let Some(gradient) = &gradient {
                                    painter.paint_gradient(window, bounds, px(16.), gradient)
                                } else {
                                    painter.paint_color(window, bounds, px(16.), &solid)
                                };
                                result.expect("instanced wide fill");
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element();
            }
        painted()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded_2xl()
            .opacity(self.opacity)
            .bg_paint(self.source(color))
            .into_any_element()
    }
    fn button(
        &self,
        id: &'static str,
        label: String,
        action: fn(&mut Lab),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0x374151))
            .hover(|s| s.bg(rgb(0x4b5563)))
            .on_click(cx.listener(move |this, _, _, cx| {
                action(this);
                cx.notify();
            }))
            .child(label)
    }
}
impl Render for Lab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.wide = window.color_status().is_presenting_wide_gamut_sdr();
        let mode = if cfg!(target_os = "linux") && self.wide {
            if self.gradient {
                "Instanced OkLab gradients · Wayland P3 SDR"
            } else if self.painter.is_some() {
                "Instanced P3 fills · Wayland P3 SDR"
            } else {
                "Offscreen P3 surfaces · Wayland P3 SDR"
            }
        } else if self.wide {
            if self.painter.is_some() {
                if self.gradient {
                    "Instanced OkLab gradients · Float16 output"
                } else {
                    "Instanced P3 fills · Float16 output"
                }
            } else {
                "Offscreen P3 surfaces · Float16 output"
            }
        } else {
            "sRGB baseline"
        };
        // Any other background shows through wherever nothing is painted.
        let solid = self
            .background
            .is_none_or(|background| background == WindowBackgroundAppearance::Opaque);
        let mut canvas = div()
            .relative()
            .w(px(960.))
            .h(px(640.))
            .overflow_hidden()
            .when(solid, |canvas| {
                canvas.bg(rgb(if self.dark { 0x101010 } else { 0xf0f0f0 }))
            });
        let red = self.surface(70., 70., 560., 400., [1., 0., 0., 1.]);
        let green = self.surface(390., 260., 470., 300., [0., 1., 0., 1.]);
        let mid = div()
            .absolute()
            .left(px(210.))
            .top(px(190.))
            .w(px(520.))
            .h(px(120.))
            .p_4()
            .bg(rgba(0xffffff80))
            .text_color(black())
            .child("sRGB overlay between surfaces");
        if self.reverse {
            canvas = canvas.child(green);
        } else {
            canvas = canvas.child(red);
        }
        if self.overlay {
            canvas = canvas.child(mid);
        }
        let second = if self.reverse {
            self.surface(70., 70., 560., 400., [1., 0., 0., 1.])
        } else {
            self.surface(390., 260., 470., 300., [0., 1., 0., 1.])
        };
        canvas = canvas.child(second);
        if self.background.is_some() {
            canvas = canvas.child(self.surface(680., 40., 240., 180., [0., 0., 1., 0.5]));
        }
        if self.overlay {
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(510.))
                    .top(px(360.))
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(rgba(0x172554d0))
                    .text_color(white())
                    .child("Native sRGB tooltip above both surfaces"),
            );
        }
        let status = window.color_status();
        let presentation = div()
            .id("presentation")
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(0x374151))
            .when(status.can_present_wide_gamut_sdr(), |s| {
                s.hover(|s| s.bg(rgb(0x4b5563)))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if !window.color_status().can_present_wide_gamut_sdr() {
                    return;
                }
                this.notice = if this.wide {
                    xgpui_ext_lab::request_presentation(window, WindowColorMode::Default)
                } else {
                    xgpui_ext_lab::negotiate_wide(window)
                };
                this.wide = window.color_status().is_presenting_wide_gamut_sdr();
                cx.notify();
            }))
            .child(if self.wide {
                "Switch to sRGB"
            } else if !status.can_present_wide_gamut_sdr() {
                "Current setup: standard SDR"
            } else {
                "Switch to P3"
            });
        let controls = div()
            .flex()
            .gap_3()
            .child(presentation)
            .child(self.button(
                "overlay",
                format!("Overlays: {}", self.overlay),
                |s| s.overlay = !s.overlay,
                cx,
            ))
            .child(self.button(
                "opacity",
                format!("Opacity: {:.2}", self.opacity),
                |s| s.opacity = if s.opacity > 0.9 { 0.5 } else { 1. },
                cx,
            ))
            .child(self.button(
                "background",
                format!("Dark: {}", self.dark),
                |s| s.dark = !s.dark,
                cx,
            ))
            .child(self.button(
                "order",
                "Reverse surfaces".into(),
                |s| s.reverse = !s.reverse,
                cx,
            ))
            .children(self.background.map(|background| {
                div()
                    .id("window-background")
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(0x374151))
                    .hover(|s| s.bg(rgb(0x4b5563)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let next = next_background(this.background.unwrap_or_default());
                        this.background = Some(next);
                        window.set_background_appearance(next);
                        cx.notify();
                    }))
                    .child(format!("Background: {background:?}"))
            }));
        // Keeps the text and controls legible over whatever is behind the window.
        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!solid, |header| {
                header.p_3().rounded_lg().bg(rgba(0x202025e0))
            })
            .child(div().text_xl().child(if self.wide {
                "Gamut Lab — wide SDR composition"
            } else {
                "Gamut Lab — standard SDR baseline"
            }))
            .child(div().child(mode))
            .child(div().text_sm().child(format!(
                "Requested: {:?} · Effective: {:?} · Display wide gamut: {:?}",
                status.requested(),
                status.effective(),
                status.display_wide_gamut()
            )))
            .when(!self.wide, |body| {
                body.child(
                    div().text_color(rgb(0xfbbf24)).child(
                        self.notice
                            .clone()
                            .unwrap_or_else(|| "Showing sRGB baseline colors.".into()),
                    ),
                )
            })
            .child(controls);
        div().size_full().flex().flex_col().gap_4().p_6()
            .when(solid, |body| body.bg(rgb(0x202025)))
            .text_color(white())
            .child(header)
            .child(canvas)
            .when(solid, |body| body.child(div().text_sm().child(if cfg!(target_os = "linux") {
                "Controls use sRGB colors. Wayland blends overlays in the encoded output space. HDR is off."
            } else {
                "Controls remain sRGB. Overlays use linear composition at surface boundaries. HDR is off."
            })))
    }
}
fn main() -> Result<()> {
    let options = Options::parse();
    ensure!(
        (1..=10000).contains(&options.frames),
        "frames must be 1..=10000"
    );
    let completion = Rc::new(RefCell::new(None));
    let capture_result = completion.clone();
    let headless = options.headless;
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.), px(920.)), cx);
        let background = options
            .backgrounds
            .then_some(WindowBackgroundAppearance::Transparent);
        let window = cx
            .open_lab_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    show: !options.headless,
                    focus: !options.headless,
                    window_background: background.unwrap_or_default(),
                    ..Default::default()
                },
                |window, cx| {
                    let mut notice = if options.sdr {
                        None
                    } else {
                        xgpui_ext_lab::negotiate_wide(window)
                    };
                    let mut wide = window.color_status().is_presenting_wide_gamut_sdr();
                    let painter = if window.color_status().supports_wide_gamut_sdr() && options.instanced {
                        match WidePainter::new() {
                            Ok(painter) => Some(painter),
                            Err(error) => {
                                eprintln!("Wide-gamut producer diagnostic: {error}");
                                notice = Some("Wide-gamut output isn’t available with the current display and graphics setup. Using standard SDR.".into());
                                let _ = xgpui_ext_lab::request_presentation(window, WindowColorMode::Default);
                                wide = false;
                                None
                            }
                        }
                    } else { None };
                    if let Some(notice) = &notice { eprintln!("{notice}"); }
                    window.set_lab_title("XGPUI Gamut Lab — color comparison");
                    cx.new(|_| Lab {
                        wide,
                        notice,
                        overlay: true,
                        opacity: 1.,
                        dark: true,
                        reverse: false,
                        painter,
                        gradient: options.gradient,
                        background,
                    })
                },
            )
            .unwrap();
        if options.headless || options.ui_png.is_some() {
            let path = options.png.or(options.ui_png);
            let frames = if headless { options.frames } else { 1 };
            cx.defer(move |cx| {
                cx.update_window(window.into(), |_, window, cx| {
                    checks::capture(window, cx, frames, path, headless, capture_result);
                })
                .expect("capture window");
            });
        }
        if !headless {
            cx.activate(true);
        }
    });
    if headless {
        completion.borrow_mut().take().unwrap_or_else(|| {
            Err(anyhow::anyhow!(
                "application exited before headless capture completed"
            ))
        })?;
    }
    Ok(())
}
