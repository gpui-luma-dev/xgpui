//! One screen for wide-gamut layer and backdrop effects: each effect next to its
//! reference, with a PASS or FAIL read back from the frame. No controls.
use anyhow::{Context as _, Result};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc, time::Duration};
use xgpui_ext_lab::{LabApp, LabWindowTitle};
use xgpui_gamut::{WideColor, instanced::WidePainter};
use xgpui_shader::{BackdropBlur, LayerEffect};

const WIDTH: f32 = 240.;
const HEIGHT: f32 = 96.;
const ROWS: [&str; 4] = [
    "Layer blur: soft edge, center stays pure P3 green",
    "Backdrop blur: P3 red and green stripes mix in the middle",
    "Layer opacity 50%: half as bright",
    "Grayscale: P3 green becomes neutral gray",
];

#[derive(Clone)]
enum Ink {
    /// Linear Display P3 primaries, which only a wide window can paint.
    Wide(WidePainter),
    // Headless windows cannot negotiate a mode for the instanced painter.
    #[cfg(all(test, target_os = "linux"))]
    WideTexture,
    /// sRGB primaries for fallback and headless checks.
    Srgb,
}

impl Ink {
    fn fill(&self, window: &mut Window, bounds: Bounds<Pixels>, red: bool) -> Result<()> {
        let [r, g] = if red { [1., 0.] } else { [0., 1.] };
        match self {
            #[cfg(all(test, target_os = "linux"))]
            Ink::WideTexture => window.paint_custom(
                CustomGeometry::RoundedRect {
                    bounds,
                    corner_radii: Default::default(),
                },
                std::sync::Arc::new(WideColor::linear_p3([r, g, 0., 1.])?),
            ),
            Ink::Wide(painter) => {
                let color = WideColor::linear_p3([r, g, 0., 1.])?;
                painter.paint_color(window, bounds, px(0.), &color)?;
            }
            Ink::Srgb => window.paint_quad(fill(bounds, Rgba { r, g, b: 0., a: 1. })),
        }
        Ok(())
    }

    /// The red and green inks in linear Display P3.
    fn linear_p3(&self) -> [[f64; 3]; 2] {
        match self {
            Ink::Srgb => [[0.8225, 0.0332, 0.0171], [0.1775, 0.9668, 0.0724]],
            _ => [[1., 0., 0.], [0., 1., 0.]],
        }
    }
}

fn inset(cell: Bounds<Pixels>, x: f32, y: f32) -> Bounds<Pixels> {
    Bounds::new(
        cell.origin + point(px(x), px(y)),
        size(cell.size.width - px(2. * x), cell.size.height - px(2. * y)),
    )
}

fn paint_cell(
    ink: &Ink,
    row: usize,
    effect: bool,
    cell: Bounds<Pixels>,
    window: &mut Window,
) -> Result<()> {
    window.paint_quad(fill(cell, rgb(0x000000)));
    let patch = |window: &mut Window| ink.fill(window, inset(cell, 40., 20.), false);
    if row == 1 {
        for stripe in 0..30 {
            let bounds = Bounds::new(
                cell.origin + point(px(stripe as f32 * 8.), px(0.)),
                size(px(8.), cell.size.height),
            );
            ink.fill(window, bounds, stripe % 2 == 0)?;
        }
        if effect {
            BackdropBlur::new(px(16.))?.paint(
                window,
                inset(cell, 40., 16.),
                Corners::default(),
                1.,
            );
        }
        return Ok(());
    }
    if !effect {
        return patch(window);
    }
    let layer = match row {
        0 => LayerEffect::blur(px(8.))?,
        2 => LayerEffect::opacity(0.5)?,
        _ => LayerEffect::grayscale(1.)?,
    };
    layer.paint(window, cell, patch)
}

/// Compare the frame's linear Display P3 pixels. `cells` holds the reference and
/// effect bounds of each row, in device pixels.
fn verify(
    frame: &LinearP3Image,
    cells: &[[Bounds<ScaledPixels>; 2]],
    scale: f32,
    [red, green]: [[f64; 3]; 2],
) -> [String; 4] {
    let sample = |cell: Bounds<ScaledPixels>, x: f32, y: f32| -> Result<[f64; 3]> {
        let x = (cell.origin.x.0 + x * scale).floor() as i64;
        let y = (cell.origin.y.0 + y * scale).floor() as i64;
        let (width, height) = (frame.size.width.0 as i64, frame.size.height.0 as i64);
        anyhow::ensure!(
            (0..width).contains(&x) && (0..height).contains(&y),
            "sample is outside the window; enlarge it"
        );
        let pixel = frame
            .pixels
            .get((y * width + x) as usize)
            .context("incomplete frame")?;
        Ok([pixel[0], pixel[1], pixel[2]].map(half))
    };
    let near = |actual: [f64; 3], expected: [f64; 3]| {
        (0..3).all(|c| (actual[c] - expected[c]).abs() < 0.02)
    };
    std::array::from_fn(|row| {
        let check = || -> Result<()> {
            let [off, on] = *cells.get(row).context("row has not painted")?;
            match row {
                0 => {
                    let (hard, soft) = (sample(off, 37., 48.)?, sample(on, 37., 48.)?);
                    anyhow::ensure!(near(hard, [0.; 3]), "reference edge is {hard:.3?}");
                    anyhow::ensure!(soft[1] > 0.03, "edge is not blurred: {soft:.3?}");
                    let center = sample(on, 120., 48.)?;
                    anyhow::ensure!(near(center, green), "center is {center:.3?}");
                }
                1 => {
                    let step = |cell| -> Result<f64> {
                        Ok((sample(cell, 116., 48.)?[0] - sample(cell, 124., 48.)?[0]).abs())
                    };
                    let contrast = red[0] - green[0];
                    anyhow::ensure!(step(off)? > 0.9 * contrast, "reference stripes are missing");
                    let remaining = step(on)?;
                    anyhow::ensure!(remaining < 0.15, "stripes remain: {remaining:.3}");
                    let mixed = sample(on, 120., 48.)?;
                    anyhow::ensure!(
                        (0.3..0.7).contains(&mixed[0]) && (0.3..0.7).contains(&mixed[1]),
                        "mix is {mixed:.3?}"
                    );
                }
                2 => {
                    let (full, half) = (sample(off, 120., 48.)?, sample(on, 120., 48.)?);
                    anyhow::ensure!(near(full, green), "reference is {full:.3?}");
                    anyhow::ensure!(
                        near(half, green.map(|c| c * 0.5)),
                        "half opacity is {half:.3?}"
                    );
                }
                _ => {
                    let gray = sample(on, 120., 48.)?;
                    anyhow::ensure!(
                        near(gray, [gray[1]; 3]) && (0.4..0.9).contains(&gray[1]),
                        "not neutral gray: {gray:.3?}"
                    );
                }
            }
            Ok(())
        };
        match check() {
            Ok(()) => "PASS".into(),
            Err(error) => format!("FAIL: {error}"),
        }
    })
}

fn half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 == 0 { 1. } else { -1. };
    let exponent = i32::from((bits >> 10) & 31);
    let fraction = f64::from(bits & 1023);
    match exponent {
        31 => f64::NAN,
        0 => sign * fraction * 2f64.powi(-24),
        _ => sign * (1024. + fraction) * 2f64.powi(exponent - 25),
    }
}

type Cells = Rc<RefCell<[[Bounds<Pixels>; 2]; 4]>>;

pub(crate) struct EffectsTest {
    ink: Ink,
    cells: Cells,
    results: Option<Result<[String; 4], String>>,
}

impl EffectsTest {
    fn new(ink: Ink) -> Self {
        Self {
            ink,
            cells: Default::default(),
            results: None,
        }
    }

    fn check(&mut self, window: &mut Window) {
        let scale = window.scale_factor();
        let cells = self
            .cells
            .borrow()
            .map(|row| row.map(|cell| cell.scale(scale)));
        if matches!(self.ink, Ink::Srgb) {
            println!("SKIP: wide SDR unavailable, showing sRGB samples");
            return;
        }
        let result = window
            .render_to_linear_p3()
            .map(|frame| verify(&frame, &cells, scale, self.ink.linear_p3()))
            .map_err(|error| format!("{error:#}"));
        match &result {
            Ok(rows) => {
                for (name, outcome) in ROWS.iter().zip(rows) {
                    println!("{outcome}  {name}");
                }
            }
            Err(error) => println!("FAIL: {error}"),
        }
        self.results = Some(result);
    }

    fn cell(&self, row: usize, column: usize) -> impl IntoElement + use<> {
        let ink = self.ink.clone();
        let cells = self.cells.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                cells.borrow_mut()[row][column] = bounds;
                if let Err(error) = paint_cell(&ink, row, column == 1, bounds, window) {
                    eprintln!("effects test row {row}: {error:#}");
                }
            },
        )
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .flex_none()
    }
}

impl Render for EffectsTest {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (verdict, color) = match &self.results {
            None if matches!(self.ink, Ink::Srgb) => (
                "Skipped — wide SDR unavailable, showing sRGB samples".to_owned(),
                0xfbbf24,
            ),
            None => ("Checking…".to_owned(), 0xe2e8f0),
            Some(Err(error)) => (format!("FAIL: {error}"), 0xf87171),
            Some(Ok(rows)) => {
                let passed = rows.iter().filter(|row| *row == "PASS").count();
                if passed == ROWS.len() {
                    (format!("PASS: all {passed} effects"), 0x4ade80)
                } else {
                    (
                        format!("FAIL: {} of {} effects", ROWS.len() - passed, ROWS.len()),
                        0xf87171,
                    )
                }
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x0f172a))
            .text_color(rgb(0xe2e8f0))
            .child(div().text_2xl().text_color(rgb(color)).child(verdict))
            .child("Left: no effect. Right: with the effect.")
            .children(ROWS.iter().enumerate().map(|(row, name)| {
                let outcome = match &self.results {
                    Some(Ok(rows)) => rows[row].clone(),
                    _ => String::new(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(format!("{name}   {outcome}"))
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(self.cell(row, 0))
                            .child(self.cell(row, 1)),
                    )
            }))
    }
}

pub(crate) fn open(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(620.), px(700.)), cx);
    cx.open_lab_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |window, cx| {
            if let Some(notice) = xgpui_ext_lab::negotiate_wide(window) {
                eprintln!("{notice}");
            }
            window.set_lab_title("XGPUI wide-gamut effects test");
            cx.new(|cx| {
                // Read back after the first frames are on screen.
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    this.update_in(cx, |view: &mut EffectsTest, window, cx| {
                        view.check(window);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
                EffectsTest::new(
                    if window.color_status().effective() == WindowColorMode::WideGamutSdr {
                        Ink::Wide(WidePainter::new().expect("wide painter"))
                    } else {
                        Ink::Srgb
                    },
                )
            })
        },
    )
    .expect("open effects test");
}

/// Exercise the same effects on D3D11 and wgpu without a window.
#[cfg(all(test, any(target_os = "windows", target_os = "linux")))]
pub(crate) mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use gpui_wgpu::WgpuHeadlessRenderer as Renderer;
    #[cfg(target_os = "windows")]
    use gpui_windows::Dx11HeadlessRenderer as Renderer;
    use std::sync::Arc;

    struct Capture {
        renderer: Renderer,
        frame: Frame,
    }

    /// The linear Display P3 frame of the last captured screenshot.
    pub(crate) type Frame = Rc<RefCell<Option<LinearP3Image>>>;

    /// A headless app that composes in linear Display P3.
    pub(crate) fn wide_context() -> (HeadlessAppContext, Frame) {
        let frame = Frame::default();
        let captured = frame.clone();
        let cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            move || {
                let renderer = Renderer::new()?;
                #[cfg(target_os = "windows")]
                let renderer = {
                    let mut renderer = renderer;
                    renderer.set_color_mode(WindowColorMode::WideGamutSdr)?;
                    renderer
                };
                Ok(Some(Box::new(Capture {
                    renderer,
                    frame: captured.clone(),
                })))
            },
        );
        (cx, frame)
    }

    impl PlatformHeadlessRenderer for Capture {
        fn render_scene_to_image(
            &mut self,
            scene: &Scene,
            extent: Size<DevicePixels>,
        ) -> Result<image::RgbaImage> {
            *self.frame.borrow_mut() =
                Some(self.renderer.render_scene_to_linear_p3(scene, extent)?);
            Ok(image::RgbaImage::new(1, 1))
        }
        fn render_scene(&mut self, scene: &Scene, extent: Size<DevicePixels>) -> Result<()> {
            self.renderer.render_scene(scene, extent)
        }
        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
            self.renderer.sprite_atlas()
        }
    }

    #[::core::prelude::v1::test]
    fn every_effect_row_passes_and_fails_without_its_effect() -> Result<()> {
        for ink in [
            Ink::Srgb,
            #[cfg(target_os = "linux")]
            Ink::WideTexture,
        ] {
            let inks = ink.linear_p3();
            let (mut cx, frame) = wide_context();
            let window = cx.open_window(size(px(620.), px(640.)), |_, cx| {
                cx.new(|_| EffectsTest::new(ink))
            })?;
            cx.simulate_window_scale_factor_change(window.into(), 1.);
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            cx.capture_screenshot(window.into())?;
            let cells = window.update(&mut cx, |view, _, _| {
                view.cells
                    .borrow()
                    .map(|row| row.map(|cell| cell.scale(1.)))
            })?;
            let frame = frame.borrow_mut().take().context("no frame")?;

            assert_eq!(
                verify(&frame, &cells, 1., inks),
                ["PASS"; 4].map(String::from)
            );
            // Comparing each reference against itself must fail every row.
            let without = cells.map(|[off, _]| [off, off]);
            for outcome in verify(&frame, &without, 1., inks) {
                assert!(outcome.starts_with("FAIL"), "{outcome}");
            }
        }
        Ok(())
    }
}
