//! Compare a main-pass brush with an independent wgpu field on the same animation.
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod renderer;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Circular,
    Exponential,
    InverseSquare,
}

use super::button;
use gpui::{prelude::*, *};
use std::time::Instant;
use xgpui_shader::{Brush, BrushPoint, TransformedBrushPoint, painted};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    Both,
    Rotate,
    Stretch,
}

#[derive(Default)]
struct Playback {
    last: Option<Instant>,
    elapsed: f32,
    frames: u32,
    fps: Option<f32>,
    changes: u64,
}

impl Playback {
    fn toggle(&mut self, now: Instant) {
        if self.last.take().is_none() {
            self.last = Some(now);
            self.elapsed = 0.;
            self.frames = 0;
            self.fps = None;
        }
    }

    fn tick(&mut self, now: Instant) -> Option<f32> {
        let dt = now.duration_since(self.last?).as_secs_f32();
        self.last = Some(now);
        if dt > 0. {
            self.elapsed += dt;
            self.frames += 1;
            if self.elapsed >= 0.5 {
                self.fps = Some(self.frames as f32 / self.elapsed);
                self.frames = 0;
                self.elapsed = 0.;
            }
        }
        // Avoid a large jump after the window has been hidden.
        Some(dt.min(0.1))
    }
}

pub(super) struct FreeformLab {
    points: Vec<TransformedBrushPoint>,
    selected: usize,
    playback: Playback,
    motion: Motion,
    all: bool,
    speed: f32,
    phases: Vec<f32>,
    original: Brush,
    edited: Brush,
    build_us: f32,
    comparison: Comparison,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    gpu: Option<Box<renderer::Renderer>>,
    error: Option<String>,
    pending: bool,
}

impl FreeformLab {
    pub(super) fn new() -> Self {
        let mut lab = Self::example(3);
        if cfg!(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "macos"
        )) {
            lab.comparison = Comparison::Exponential;
        }
        lab
    }

    fn example(count: usize) -> Self {
        let palette = [0xff6545, 0x5644e8, 0x16dcc4, 0xffbc42, 0xdb428d];
        let side = if count == 16 { 4 } else { 2 };
        let points: Vec<_> = (0..count)
            .map(|i| {
                let position = if count == 3 {
                    [[0.24, 0.24], [0.80, 0.42], [0.38, 0.82]][i]
                } else {
                    [i % side, i / side].map(|v| 0.12 + 0.76 * v as f32 / (side - 1) as f32)
                };
                let color = rgb(palette[i % palette.len()]);
                let point = BrushPoint::new(position, [color.r, color.g, color.b, 1.]);
                if i == 0 {
                    point.transformed(30., 4.)
                } else {
                    point.transformed(0., 1.)
                }
            })
            .collect();
        let start = Instant::now();
        let edited = Brush::freeform_interactive(&points).unwrap();
        let build_us = start.elapsed().as_secs_f32() * 1e6;
        Self {
            build_us,
            comparison: Comparison::Circular,
            error: None,
            pending: false,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            gpu: None,
            original: Brush::freeform(points.iter().map(|p| p.point).collect()).unwrap(),
            edited,
            selected: 0,
            playback: Playback::default(),
            motion: Motion::Both,
            all: false,
            speed: 1.,
            phases: points.iter().map(|p| Self::phase(p.stretch)).collect(),
            points,
        }
    }

    fn phase(stretch: f32) -> f32 {
        stretch
            .log(TransformedBrushPoint::MAX_STRETCH)
            .clamp(-1., 1.)
            .asin()
    }

    fn refresh(&mut self) {
        let start = Instant::now();
        let next = Brush::freeform_interactive(&self.points).unwrap();
        self.build_us = start.elapsed().as_secs_f32() * 1e6;
        if !self.edited.shares_fill_program(&next) {
            self.playback.changes += 1;
        }
        self.edited = next;
    }

    fn advance(&mut self, dt: f32) {
        use std::f32::consts::{FRAC_PI_2, TAU};
        for (i, point) in self.points.iter_mut().enumerate() {
            if !self.all && i != self.selected {
                continue;
            }
            let step = dt * self.speed * (1. + i as f32 / 16.);
            if self.motion != Motion::Stretch {
                point.angle_degrees = (point.angle_degrees + 45. * step).rem_euclid(180.);
            }
            if self.motion != Motion::Rotate {
                let prev = self.phases[i].sin();
                self.phases[i] = (self.phases[i] + FRAC_PI_2 * step).rem_euclid(TAU);
                let wave = self.phases[i].sin();
                // Exercise exact neutral even when a frame skips the zero.
                point.stretch = if prev * wave < 0. {
                    1.
                } else {
                    TransformedBrushPoint::MAX_STRETCH.powf(wave).clamp(
                        TransformedBrushPoint::MIN_STRETCH,
                        TransformedBrushPoint::MAX_STRETCH,
                    )
                };
            }
        }
        self.refresh();
    }

    fn adjust(&mut self, degrees: f32, factor: f32) {
        let point = &mut self.points[self.selected];
        point.angle_degrees = (point.angle_degrees + degrees).rem_euclid(180.);
        point.stretch = (point.stretch * factor).clamp(
            TransformedBrushPoint::MIN_STRETCH,
            TransformedBrushPoint::MAX_STRETCH,
        );
        self.playback.last = None;
        self.phases[self.selected] = Self::phase(point.stretch);
        self.refresh();
    }

    fn gpu_preview(
        &mut self,
        window: &mut Window,
        size: [u32; 2],
        height: f32,
    ) -> (String, AnyElement) {
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        if self.error.is_none() {
            let result = (|| {
                if self.gpu.is_none() {
                    self.gpu = Some(Box::new(renderer::Renderer::new()?));
                }
                self.gpu.as_mut().unwrap().render(
                    &self.points,
                    size,
                    self.comparison == Comparison::Exponential,
                )
            })();
            match result {
                Ok(preview) => {
                    self.pending = preview.retry;
                    if preview.retry || (preview.submitted && self.playback.last.is_none()) {
                        window.request_animation_frame();
                    }
                    let surface = preview.surface;
                    return (
                        preview.diagnostics,
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                surface.paint(window, cx, bounds, Corners::all(px(8.)));
                            },
                        )
                        .w_full()
                        .h(px(height))
                        .into_any_element(),
                    );
                }
                Err(error) => {
                    eprintln!("Freeform wgpu: {error:#}");
                    self.error = Some(format!("{error:#}"));
                    self.pending = false;
                    self.gpu = None;
                }
            }
        }
        (
            "Select a wgpu mode to retry".into(),
            div()
                .h(px(height))
                .p_3()
                .overflow_hidden()
                .text_color(rgb(0xffaf80))
                .child(
                    self.error
                        .clone()
                        .unwrap_or_else(|| "Interop unavailable on this platform".into()),
                )
                .into_any_element(),
        )
    }

    fn reset(&mut self) {
        for p in &mut self.points {
            *p = p.point.transformed(0., 1.);
        }
        self.phases.fill(0.);
        self.playback = Playback::default();
        self.refresh();
    }
}

impl Render for FreeformLab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(dt) = self.playback.tick(Instant::now()) {
            // Retry the same pose if the compositor still owns every slot.
            if !self.pending {
                self.advance(dt);
            }
            window.request_animation_frame();
        }
        let row = || div().flex().items_center().gap_2().flex_wrap();
        let accent = rgb(0x375b81);
        let mut counts = row().child("Freeform   /   Points");
        for count in [3usize, 4, 16] {
            counts = counts.child(
                button(("count", count), count.to_string())
                    .debug_selector(|| format!("count-{count}"))
                    .when(count == self.points.len(), |b| b.bg(accent))
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        let mut preset = Self::example(count);
                        preset.comparison = lab.comparison;
                        #[cfg(any(
                            target_os = "linux",
                            target_os = "windows",
                            target_os = "macos"
                        ))]
                        {
                            preset.gpu = lab.gpu.take();
                        }
                        *lab = preset;
                        cx.notify();
                    })),
            );
        }
        let running = self.playback.last.is_some();
        let timing = self.playback.fps.map_or_else(
            || "— FPS   ·   — ms/frame".to_owned(),
            |fps| format!("{fps:.1} FPS   ·   {:.2} ms/frame", 1000. / fps),
        );
        counts = counts.child(div().ml_4().text_color(rgb(0x83e8cc)).child(format!(
            "{}   ·   Shared view   ·   {timing}",
            if running { "Live" } else { "Paused" }
        )));
        let mut controls = row().child(
            button("run", if running { "Pause" } else { "Run" })
                .debug_selector(|| "run".into())
                .bg(rgb(0x176955))
                .on_click(cx.listener(|lab, _, _, cx| {
                    lab.playback.toggle(Instant::now());
                    cx.notify();
                })),
        );
        for (mode, label) in [
            (Motion::Both, "Both"),
            (Motion::Rotate, "Rotation"),
            (Motion::Stretch, "Stretch"),
        ] {
            controls = controls.child(
                button(label, label)
                    .debug_selector(|| label.into())
                    .when(self.motion == mode, |b| b.bg(accent))
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        lab.motion = mode;
                        cx.notify();
                    })),
            );
        }
        controls = controls
            .child(
                button(
                    "scope",
                    if self.all {
                        "All points"
                    } else {
                        "Selected point"
                    },
                )
                .debug_selector(|| "scope".into())
                .ml_2()
                .on_click(cx.listener(|lab, _, _, cx| {
                    lab.all = !lab.all;
                    cx.notify();
                })),
            )
            .child(div().ml_2().child("Speed"));
        for (speed, label) in [(0.25, "0.25×"), (1., "1×"), (2., "2×"), (4., "4×")] {
            controls = controls.child(
                button(("speed", (speed * 4.) as usize), label)
                    .debug_selector(|| format!("speed-{label}"))
                    .when(self.speed == speed, |b| b.bg(accent))
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        lab.speed = speed;
                        cx.notify();
                    })),
            );
        }
        let mut modes = row().child("Compare with");
        for (mode, name) in [
            (Comparison::Exponential, "wgpu · Exponential"),
            (Comparison::InverseSquare, "wgpu · Inverse square"),
            (Comparison::Circular, "Circular brush"),
        ] {
            modes = modes.child(
                button(name, name)
                    .debug_selector(|| name.into())
                    .when(self.comparison == mode, |b| b.bg(accent))
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        lab.pending = false;
                        lab.comparison = mode;
                        lab.error = None;
                        cx.notify();
                    })),
            );
        }
        let width = ((f32::from(window.viewport_size().width) - 48.) / 2.)
            .floor()
            .max(1.);
        let height = 300.;
        let panel = |name: &'static str, info: String, content: AnyElement| {
            div()
                .w(px(width))
                .flex()
                .flex_col()
                .gap_1()
                .child(name)
                .child(content)
                .child(div().text_sm().text_color(rgb(0xb2c1d9)).child(info))
        };
        let fill = |brush: Brush| {
            painted()
                .w_full()
                .h(px(height))
                .rounded(px(8.))
                .bg_brush(brush)
                .into_any_element()
        };
        let brush_panel = panel(
            "Shader brush · Inverse square",
            format!(
                "CPU build {:.1} µs  ·  {} program changes",
                self.build_us, self.playback.changes
            ),
            fill(self.edited.clone()),
        );
        let other = if self.comparison == Comparison::Circular {
            panel(
                "Circular brush",
                "Static reference".into(),
                fill(self.original.clone()),
            )
        } else {
            let size = [width, height]
                .map(|v| (v * window.scale_factor()).round().clamp(1., 4096.) as u32);
            let (info, content) = self.gpu_preview(window, size, height);
            panel(
                if self.comparison == Comparison::Exponential {
                    "wgpu · Exponential"
                } else {
                    "wgpu · Inverse square"
                },
                info,
                content,
            )
        };
        let previews = div().flex().gap(px(8.)).child(brush_panel).child(other);
        let mut selection = row().child("Edit point");
        for i in 0..self.points.len() {
            selection = selection.child(
                button(("point", i), (i + 1).to_string())
                    .debug_selector(|| format!("point-{}", i + 1))
                    .when(i == self.selected, |b| b.bg(accent))
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        lab.selected = i;
                        cx.notify();
                    })),
            );
        }
        let p = self.points[self.selected];
        let [r, g, b, a] = p.point.color;
        let mut edits = row()
            .child(div().size(px(20.)).rounded_full().bg(Rgba { r, g, b, a }))
            .child(format!(
                "Point {}   ({:.2}, {:.2})    ·    {:.0}°    ·    {:.2}×",
                self.selected + 1,
                p.point.position[0],
                p.point.position[1],
                p.angle_degrees,
                p.stretch
            ));
        for (label, degrees, factor) in [
            ("−15°", -15., 1.),
            ("+15°", 15., 1.),
            ("÷2", 0., 0.5),
            ("×2", 0., 2.),
        ] {
            edits = edits.child(
                button(label, label)
                    .debug_selector(|| label.into())
                    .on_click(cx.listener(move |lab, _, _, cx| {
                        lab.adjust(degrees, factor);
                        cx.notify();
                    })),
            );
        }
        div().id("freeform").size_full().overflow_y_scroll().bg(rgb(0x151a24)).text_color(white())
            .child(div().flex().flex_col().gap_3().p(px(20.))
                .child(counts).child(controls).child(modes).child(previews).child(selection)
                .child(edits.child(button("reset","Reset all").debug_selector(|| "reset".into()).on_click(cx.listener(|lab, _, _, cx| {
                    lab.reset();
                    cx.notify();
                }))))
                .child(div().text_color(rgb(0xb2c1d9)).child("Manual edits pause playback. Compare inverse square on both sides to check shape and color.")))
    }
}

#[cfg(test)]
mod tests {
    use super::{FreeformLab, TransformedBrushPoint};
    use clap::Parser;

    #[cfg(debug_assertions)]
    #[test]
    fn freeform_clicks_update_the_selected_point_and_reset_both_shapes() {
        use gpui::{TestAppContext, TestDispatcher, px, size};
        let mut app = TestAppContext::build_with_text_system(
            TestDispatcher::new(0),
            None,
            std::sync::Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
                "IBM Plex Sans",
            )),
        );
        app.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
            "../../../../gpui/crates/gpui_platform_web/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"
        ))]).unwrap();
        let (view, cx) = app.add_window_view(|_, _| FreeformLab::example(3));
        cx.simulate_resize(size(px(1000.), px(800.)));
        for selector in ["count-16", "point-16", "×2", "+15°"] {
            let bounds = cx.debug_bounds(selector).unwrap();
            cx.simulate_click(bounds.center(), Default::default());
        }
        view.read_with(cx, |lab, _| {
            assert_eq!(lab.selected, 15);
            assert_eq!(lab.points[15].stretch, 2.);
            assert_eq!(lab.points[15].angle_degrees, 15.);
            assert_eq!(lab.points[0].stretch, 4.);
        });
        for selector in ["Stretch", "scope", "speed-4×", "run"] {
            let bounds = cx.debug_bounds(selector).unwrap();
            cx.simulate_click(bounds.center(), Default::default());
        }
        view.read_with(cx, |lab, _| {
            assert!(lab.playback.last.is_some());
            assert!(lab.motion == super::Motion::Stretch && lab.all);
            assert_eq!(lab.speed, 4.);
        });
        let pause = cx.debug_bounds("run").unwrap();
        cx.simulate_click(pause.center(), Default::default());
        view.read_with(cx, |lab, _| assert!(lab.playback.last.is_none()));
        let reset = cx.debug_bounds("reset").unwrap();
        cx.simulate_click(reset.center(), Default::default());
        view.read_with(cx, |lab, _| {
            assert!(lab.points.iter().all(|p| p.stretch == 1.))
        });
    }

    #[test]
    fn freeform_playback_excludes_paused_time() {
        use std::time::{Duration, Instant};
        let mut playback = super::Playback::default();
        let start = Instant::now();
        playback.toggle(start);
        for i in 1..=8 {
            playback.tick(start + Duration::from_micros(i * 62500));
        }
        assert_eq!(playback.fps, Some(16.));
        playback.toggle(start + Duration::from_secs(1));
        let later = start + Duration::from_secs(60);
        assert!(playback.tick(later).is_none());
        playback.toggle(later);
        assert_eq!(playback.tick(later + Duration::from_millis(20)), Some(0.02));
        assert!(playback.fps.is_none());
    }

    #[test]
    fn freeform_motion_crosses_neutral_and_keeps_the_live_program() {
        for count in [3, 4, 16] {
            let mut lab = FreeformLab::example(count);
            let original = lab.original.clone();
            let other = lab.points[1];
            lab.motion = super::Motion::Rotate;
            lab.speed = 2.;
            lab.advance(0.1);
            assert_eq!(lab.points[0].angle_degrees, 39.);
            assert_eq!(lab.points[0].stretch, 4.);
            lab.motion = super::Motion::Stretch;
            let mut neutral = 0;
            for _ in 0..240 {
                lab.advance(1. / 60.);
                if lab.points[0].stretch == 1. {
                    neutral += 1;
                }
            }
            assert!(neutral >= 3);
            assert_eq!(lab.points[0].angle_degrees, 39.);
            assert_eq!(lab.points[1], other);
            lab.motion = super::Motion::Both;
            lab.all = true;
            lab.advance(0.05);
            assert!(lab.points[1].angle_degrees > 0. && lab.points[1].stretch > 1.);
            assert_ne!(lab.points[1].stretch, lab.points[2].stretch);
            assert_eq!(lab.playback.changes, 0);
            assert!(lab.original.shares_fill_program(&original));
            lab.edited = original;
            lab.refresh();
            assert_eq!(lab.playback.changes, 1);
        }
    }

    #[test]
    fn freeform_view_is_interactive_only() {
        assert!(
            crate::Options::try_parse_from(["paint-lab", "--freeform"])
                .unwrap()
                .freeform
        );
        for flag in ["--corners", "--headless"] {
            assert!(crate::Options::try_parse_from(["paint-lab", "--freeform", flag]).is_err());
        }
    }

    #[test]
    fn freeform_edits_are_independent_and_bounded() {
        for count in [3, 4, 16] {
            let mut lab = FreeformLab::example(count);
            let first = lab.points[0];
            lab.selected = count - 1;
            lab.adjust(-15., 2.);
            assert_eq!(lab.points[lab.selected].angle_degrees, 165.);
            assert_eq!(lab.points[lab.selected].stretch, 2.);
            lab.adjust(15., 16.);
            assert_eq!(
                lab.points[lab.selected].stretch,
                TransformedBrushPoint::MAX_STRETCH
            );
            lab.adjust(0., 1. / 128.);
            assert_eq!(
                lab.points[lab.selected].stretch,
                TransformedBrushPoint::MIN_STRETCH
            );
            assert_eq!(lab.points[0], first);
            lab.reset();
            assert!(
                lab.points
                    .iter()
                    .all(|p| p.stretch == 1. && p.angle_degrees == 0.)
            );
        }
    }
}
