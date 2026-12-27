//! GPU Canvas Workbench (#197): an editable GPU workload in an engine on its
//! own wgpu device, presented through `xgpui-gpu-interop` beside ordinary
//! controls.
//!
//! - The engine keeps a persistent working image. Pointer strokes append
//!   dabs; a compute pass edits only the touched region.
//! - Each edit revision is published as an immutable RGBA16F linear-P3
//!   snapshot into an engine surface slot. Frames with no edits publish
//!   nothing, and the published snapshot is never modified.
//! - The canvas and the thumbnail place the same published revision. A wide
//!   window shows it in wide gamut, any other window as an sRGB preview.
//! - Right-click inspects a 4×4 region asynchronously; the values carry the
//!   revision they belong to.
//!
//! Modes: interactive (default); `--demo` paints scripted strokes;
//! `--run-seconds N` prints a summary and exits; `--check` replays an edit
//! script against a CPU reference without a window.

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn main() {
    eprintln!("gpu-canvas-workbench requires macOS, Linux or Windows; see issue #197");
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn main() -> anyhow::Result<()> {
    workbench::main()
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod check;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod driver;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod engine;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod oracle;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod workbench {
    use crate::check::percentile;
    use crate::driver::EngineDriver;
    use crate::engine::{BACKEND, Inspection};
    use crate::oracle::{Dab, HEIGHT, WIDTH, published};
    use anyhow::{Result, ensure};
    use clap::Parser;
    use gpui::{prelude::*, *};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        time::Instant,
    };
    use xgpui_ext_lab::{LabApp, LabWindowTitle};
    use xgpui_gpu_interop::EngineSurface;

    #[cfg(target_os = "macos")]
    const TRANSPORT: &str = "zero-copy IOSurface ring";
    #[cfg(target_os = "linux")]
    const TRANSPORT: &str = "zero-copy opaque-fd ring";
    #[cfg(target_os = "windows")]
    const TRANSPORT: &str = "zero-copy shared-handle ring";
    const RADIUS: f32 = 8.;

    #[derive(Parser)]
    #[command(about = "Editable GPU canvas in an independent wgpu engine, presented into xgpui")]
    struct Options {
        /// Replay an edit script against the CPU reference, without a window.
        #[arg(long)]
        check: bool,
        /// Paint scripted strokes continuously.
        #[arg(long)]
        demo: bool,
        /// Use a standard window (RGBA16F slots are shown as an sRGB preview).
        #[arg(long)]
        sdr: bool,
        /// Show the window for this many seconds, print a summary, exit.
        #[arg(long)]
        run_seconds: Option<f32>,
        /// Ring length (2..=8).
        #[arg(long, default_value_t = 3)]
        slots: usize,
        /// Open a second window placing the same published revision.
        #[arg(long)]
        second_window: bool,
        /// Minimize the main window after this many seconds (hidden-window
        /// run; the second window keeps stepping the engine).
        #[arg(long)]
        minimize_after: Option<f32>,
        /// Resize the second window every 0.5 s (presentation-only change).
        #[arg(long)]
        resize_second: bool,
        /// Destroy the engine's device after this many seconds; the
        /// workbench keeps the last frame, then rebuilds on a new device by
        /// replaying its edit log.
        #[arg(long)]
        lose_device_after: Option<f32>,
        /// Run the engine on the UI thread (for comparison). By default it
        /// runs on its own thread and the UI never waits for it.
        #[arg(long)]
        ui_thread_engine: bool,
        /// Animate zoom and pan of the main canvas (presentation only).
        #[arg(long)]
        pan_zoom: bool,
        /// Start with the canvas split: wide gamut on the left half, sRGB
        /// preview on the right, so out-of-sRGB colour shows as a seam.
        #[arg(long)]
        compare: bool,
        /// Upload edits with queued buffer writes instead of the staging
        /// belt (for comparison).
        #[arg(long)]
        queue_uploads: bool,
        /// Keep GPUI's default animation throttling of unfocused windows
        /// (about 30 fps). By default the workbench animates every window at
        /// the display rate, so measurements reflect compositing, not power
        /// policy.
        #[arg(long)]
        throttle_inactive: bool,
    }

    /// GPUI's per-window throttle for unfocused animating windows
    /// (`WindowOptions::inactive_frame_interval`, default 33.3 ms).
    fn inactive_frame_interval(throttle: bool) -> Option<std::time::Duration> {
        if throttle {
            WindowOptions::default().inactive_frame_interval
        } else {
            None
        }
    }

    /// Per-window measurements of a second window.
    #[derive(Default)]
    struct ViewerStats {
        frame_times: Vec<f32>,
        last_frame: Option<Instant>,
        last_presents: u64,
        new_frames: u64,
        repeated_frames: u64,
        size: Size<Pixels>,
        sizes_seen: Vec<Size<Pixels>>,
        wide: bool,
    }

    /// A second window placing the same published revision as the main one.
    /// It also steps the engine, so edits progress while the main window is
    /// hidden.
    struct Viewer {
        workbench: WeakEntity<Workbench>,
        surface: EngineSurface,
        stats: Rc<RefCell<ViewerStats>>,
    }

    impl Render for Viewer {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let now = Instant::now();
            // Follow the engine across device generations (#197 recovery).
            if let Some(workbench) = self.workbench.upgrade() {
                self.surface = workbench.read(cx).engine.surface().clone();
            }
            let presents = self.surface.stats().presents;
            {
                let mut stats = self.stats.borrow_mut();
                if let Some(last) = stats.last_frame.replace(now) {
                    stats
                        .frame_times
                        .push(now.duration_since(last).as_secs_f32() * 1000.);
                }
                if presents != stats.last_presents {
                    stats.new_frames += 1;
                    stats.last_presents = presents;
                } else {
                    stats.repeated_frames += 1;
                }
                stats.size = window.viewport_size();
                let size = stats.size;
                if !stats.sizes_seen.contains(&size) {
                    stats.sizes_seen.push(size);
                }
                stats.wide = window.color_status().is_presenting_wide_gamut_sdr();
            }
            let busy = self
                .workbench
                .update(cx, |workbench, cx| workbench.step(cx))
                .unwrap_or(false);
            if busy {
                window.request_animation_frame();
            }
            let revision = self
                .workbench
                .upgrade()
                .map(|workbench| workbench.read(cx).engine.stats().published_revision)
                .unwrap_or(0);
            let stats = self.stats.borrow();
            let surface = self.surface.clone();
            div()
                .size_full()
                .bg(rgb(0x1b1b1b))
                .text_color(rgb(0xe8e8e8))
                .text_sm()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                // One fixed-height line, truncated: changing counters must
                // never re-wrap and shift the placement below.
                .child(div().flex_none().h(px(20.)).w_full().truncate().text_color(rgb(0xb0b0b0)).child(format!(
                    "Second window · revision {revision} · {:.0}×{:.0} · {} · {} new / {} repeated frames",
                    f32::from(stats.size.width),
                    f32::from(stats.size.height),
                    if stats.wide { "wide-gamut" } else { "sRGB preview" },
                    stats.new_frames,
                    stats.repeated_frames,
                )))
                .child(
                    div().flex_1().min_h_0().child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                surface.paint(window, cx, bounds, Corners::all(px(RADIUS)))
                            },
                        )
                        .size_full(),
                    ),
                )
        }
    }

    /// Brush colours, linear Display P3, with an approximate sRGB swatch.
    const COLORS: [(&str, [f32; 3], u32); 6] = [
        ("P3 red", [1., 0., 0.], 0xff2a1a),
        ("P3 green", [0., 1., 0.], 0x2aff3a),
        ("P3 blue", [0., 0., 1.], 0x2a40ff),
        ("orange", [0.8, 0.3, 0.05], 0xe89540),
        ("near-black", [0.004, 0.004, 0.004], 0x0e0e0e),
        ("white", [1., 1., 1.], 0xffffff),
    ];
    const RADII: [f32; 3] = [4., 10., 24.];
    const OPACITIES: [f32; 3] = [0.25, 0.6, 1.];
    const EXPOSURES: [f32; 5] = [-1., -0.5, 0., 0.5, 1.];

    #[derive(Clone, Copy, PartialEq)]
    enum Presentation {
        Auto,
        Preview,
    }

    struct Workbench {
        engine: EngineDriver,
        color: usize,
        radius: f32,
        opacity: f32,
        presentation: Presentation,
        wide: bool,
        notice: Option<String>,
        canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
        last_point: Option<Point<f32>>,
        inspection: Option<Inspection>,
        inspect_rejected: bool,
        /// Snapshots held back on purpose (pressure test): each pins a slot.
        held: Vec<std::sync::Arc<dyn CustomContent>>,
        demo: bool,
        demo_step: u32,
        error: Option<String>,
        started: Instant,
        run_seconds: Option<f32>,
        frame_times: Vec<f32>,
        last_frame: Option<Instant>,
        sdr: bool,
        resize_second: bool,
        lose_after: Option<f32>,
        /// Canvas view: zoom (1..=8) and pan (slot pixel at the top-left).
        /// Presentation only: never republishes.
        zoom: f32,
        pan: Point<f32>,
        pan_zoom_script: bool,
        compare: bool,
        view_changes: u64,
        lost_at: Option<Instant>,
        throttle_inactive: bool,
        viewers: Vec<(WeakEntity<Viewer>, Rc<RefCell<ViewerStats>>)>,
        last_step: Option<Instant>,
        last_published: u64,
        minimize_after: Option<f32>,
        minimized: bool,
        quitting: bool,
    }

    impl Workbench {
        fn lose_device(&mut self) {
            // The driver reports the loss and rebuilds by replay (on the
            // engine thread by default).
            self.engine.lose_device();
            self.lost_at = Some(Instant::now());
        }

        fn busy(&self) -> bool {
            self.demo
                || self.pan_zoom_script
                || self.run_seconds.is_some()
                || self.engine.status().busy()
        }

        /// Advance the engine once per display frame, from whichever window
        /// renders: apply edits, publish, collect inspections, wake the
        /// other windows when a new revision is published. Returns whether
        /// more frames are needed.
        fn step(&mut self, cx: &mut Context<Self>) -> bool {
            let now = Instant::now();
            if self
                .last_step
                .is_some_and(|last| now.duration_since(last).as_secs_f32() < 0.004)
            {
                return self.busy();
            }
            self.last_step = Some(now);
            if let Some(limit) = self.run_seconds
                && !self.quitting
                && self.started.elapsed().as_secs_f32() >= limit
            {
                self.quitting = true;
                println!("{}", self.summary());
                for (_, stats) in &self.viewers {
                    let stats = stats.borrow();
                    println!(
                        "second window: {} frames ({} new / {} repeated), frame interval ms p50 {:.2} p95 {:.2} max {:.2}; {:.0}×{:.0} {}, {} sizes shown",
                        stats.frame_times.len() + 1,
                        stats.new_frames,
                        stats.repeated_frames,
                        percentile(&stats.frame_times, 0.5),
                        percentile(&stats.frame_times, 0.95),
                        percentile(&stats.frame_times, 1.),
                        f32::from(stats.size.width),
                        f32::from(stats.size.height),
                        if stats.wide { "wide" } else { "standard" },
                        stats.sizes_seen.len(),
                    );
                }
                if let Some(error) = &self.error {
                    println!("engine error: {error}");
                }
                cx.quit();
            }
            if self.demo {
                self.demo_frame();
            }
            if self.pan_zoom_script {
                let t = self.started.elapsed().as_secs_f32();
                let zoom = 1. + 3. * (0.5 - 0.5 * (t * 1.7).cos());
                let visible = point(WIDTH as f32 / zoom, HEIGHT as f32 / zoom);
                self.set_view(
                    zoom,
                    point(
                        (WIDTH as f32 - visible.x) * (0.5 + 0.5 * (t * 0.9).sin()),
                        (HEIGHT as f32 - visible.y) * (0.5 + 0.5 * (t * 1.3).cos()),
                    ),
                );
            }
            if let Some(after) = self.lose_after
                && self.lost_at.is_none()
                && self.started.elapsed().as_secs_f32() >= after
            {
                self.lose_device();
            }
            self.error = self.engine.step().error.clone();
            if let Some(found) = self.engine.take_inspections().pop()
                && found.generation == self.engine.generation()
            {
                self.inspection = Some(found);
            }
            let published = self.engine.stats().published_revision;
            if published != self.last_published {
                self.last_published = published;
                self.viewers
                    .retain(|(viewer, _)| viewer.upgrade().is_some());
                let viewers: Vec<_> = self.viewers.iter().map(|(v, _)| v.clone()).collect();
                cx.defer(move |cx| {
                    for viewer in viewers {
                        let _ = viewer.update(cx, |_, cx| cx.notify());
                    }
                });
            }
            self.busy()
        }

        /// Open a second window on the same surface. Deferred: the new
        /// window draws (and steps this engine) as soon as it opens, which
        /// must happen outside this entity's update.
        fn open_viewer(&mut self, cx: &mut Context<Self>) {
            let surface = self.engine.surface().clone();
            let workbench = cx.entity().downgrade();
            let sdr = self.sdr;
            let resize = self.resize_second;
            let throttle = self.throttle_inactive;
            cx.defer(move |cx| {
                let stats = Rc::new(RefCell::new(ViewerStats::default()));
                let created: Rc<Cell<Option<WeakEntity<Viewer>>>> = Rc::new(Cell::new(None));
                let (slot, viewer_stats, owner) =
                    (created.clone(), stats.clone(), workbench.clone());
                let bounds = Bounds::new(point(px(120.), px(120.)), size(px(560.), px(400.)));
                let opened = cx.open_lab_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        inactive_frame_interval: inactive_frame_interval(throttle),
                        ..Default::default()
                    },
                    move |window, cx| {
                        if !sdr {
                            xgpui_ext_lab::negotiate_wide(window);
                        }
                        window.set_lab_title("Workbench · second window");
                        let viewer = cx.new(|_| Viewer {
                            workbench: owner,
                            surface,
                            stats: viewer_stats,
                        });
                        slot.set(Some(viewer.downgrade()));
                        viewer
                    },
                );
                if resize && let Ok(handle) = &opened {
                    let handle = *handle;
                    cx.spawn(async move |cx| {
                        let sizes = [(800., 520.), (360., 260.), (560., 400.)];
                        for i in 0.. {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(500))
                                .await;
                            let (w, h) = sizes[i % sizes.len()];
                            let resized = cx.update(|cx| {
                                handle
                                    .update(cx, |_, window, _| window.resize(size(px(w), px(h))))
                                    .is_ok()
                            });
                            if !resized {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                let _ = workbench.update(cx, |workbench, cx| {
                    match (opened, created.take()) {
                        (Ok(_), Some(viewer)) => workbench.viewers.push((viewer, stats)),
                        (Err(error), _) => {
                            workbench.error = Some(format!("second window: {error:#}"))
                        }
                        _ => {}
                    }
                    cx.notify();
                });
            });
        }

        /// Window pixels per slot pixel on the main canvas.
        fn view_scale(&self) -> Option<f32> {
            let bounds = self.canvas_bounds.get();
            (bounds.size.width > px(0.))
                .then(|| f32::from(bounds.size.width) / WIDTH as f32 * self.zoom)
        }

        /// Window position to slot pixel, through the current zoom and pan.
        fn slot_point(&self, position: Point<Pixels>) -> Option<Point<f32>> {
            let bounds = self.canvas_bounds.get();
            let scale = self.view_scale()?;
            Some(point(
                f32::from(position.x - bounds.origin.x) / scale + self.pan.x,
                f32::from(position.y - bounds.origin.y) / scale + self.pan.y,
            ))
        }

        /// Set zoom and pan, keeping the view inside the image.
        fn set_view(&mut self, zoom: f32, pan: Point<f32>) {
            let zoom = zoom.clamp(1., 8.);
            let max = point(
                WIDTH as f32 * (1. - 1. / zoom),
                HEIGHT as f32 * (1. - 1. / zoom),
            );
            let pan = point(pan.x.clamp(0., max.x), pan.y.clamp(0., max.y));
            if zoom != self.zoom || pan != self.pan {
                self.zoom = zoom;
                self.pan = pan;
                self.view_changes += 1;
            }
        }

        fn scroll_view(&mut self, event: &ScrollEvent) {
            let Some(scale) = self.view_scale() else {
                return;
            };
            let delta = event.delta.pixel_delta(px(24.));
            if event.modifiers.platform || event.modifiers.control {
                // Zoom about the cursor: its slot pixel stays under it.
                let Some(anchor) = self.slot_point(event.position) else {
                    return;
                };
                let zoom = (self.zoom * (f32::from(delta.y) * 0.005).exp()).clamp(1., 8.);
                let bounds = self.canvas_bounds.get();
                let scale = f32::from(bounds.size.width) / WIDTH as f32 * zoom;
                self.set_view(
                    zoom,
                    point(
                        anchor.x - f32::from(event.position.x - bounds.origin.x) / scale,
                        anchor.y - f32::from(event.position.y - bounds.origin.y) / scale,
                    ),
                );
            } else {
                self.set_view(
                    self.zoom,
                    point(
                        self.pan.x - f32::from(delta.x) / scale,
                        self.pan.y - f32::from(delta.y) / scale,
                    ),
                );
            }
        }

        fn dab_at(&mut self, at: Point<f32>) {
            self.engine.dab(Dab {
                x: at.x,
                y: at.y,
                radius: self.radius,
                opacity: self.opacity,
                color: COLORS[self.color].1,
            });
        }

        /// Dabs every third of a radius from the last point to `to`.
        fn stroke_to(&mut self, to: Point<f32>) {
            let Some(from) = self.last_point.replace(to) else {
                self.dab_at(to);
                return;
            };
            let (dx, dy) = (to.x - from.x, to.y - from.y);
            let steps = ((dx * dx + dy * dy).sqrt() / (self.radius / 3.).max(1.)).ceil() as u32;
            for i in 1..=steps.max(1) {
                let t = i as f32 / steps.max(1) as f32;
                self.dab_at(point(from.x + dx * t, from.y + dy * t));
            }
        }

        fn demo_frame(&mut self) {
            let t = self.demo_step as f32 * 0.05;
            self.demo_step += 1;
            let (color, radius, opacity) = (self.color, self.radius, self.opacity);
            self.color = (self.demo_step / 120) as usize % COLORS.len();
            self.radius = RADII[(self.demo_step / 120) as usize % RADII.len()];
            self.opacity = 0.6;
            let to = point(
                WIDTH as f32 * (0.5 + 0.42 * (t * 1.3).sin()),
                HEIGHT as f32 * (0.5 + 0.4 * (t * 2.1).cos()),
            );
            if self.demo_step.is_multiple_of(120) {
                self.last_point = None;
            }
            self.stroke_to(to);
            if self.demo_step.is_multiple_of(30) {
                self.inspect_rejected = !self.engine.inspect(to.x as u32, to.y as u32);
            }
            (self.color, self.radius, self.opacity) = (color, radius, opacity);
        }

        fn placement(&self, width: f32, height: f32, track: bool) -> impl IntoElement {
            let surface = self.engine.surface().clone();
            let bounds_cell = self.canvas_bounds.clone();
            let preview = self.presentation == Presentation::Preview;
            let compare = track && self.compare && self.wide;
            let (zoom, pan) = if track {
                (self.zoom, self.pan)
            } else {
                (1., point(0., 0.))
            };
            div()
                .w(px(width))
                .h(px(height))
                .rounded(px(RADIUS))
                .border_1()
                .border_color(rgb(0x3a3a3a))
                .child(
                    canvas(
                        move |bounds, _, _| {
                            if track {
                                bounds_cell.set(bounds);
                            }
                        },
                        move |bounds, _, window, cx| {
                            // Zoom and pan place the same frame larger and
                            // offset, clipped to the canvas: no republish.
                            let scale = f32::from(bounds.size.width) / WIDTH as f32 * zoom;
                            let placed = Bounds::new(
                                point(
                                    bounds.origin.x - px(pan.x * scale),
                                    bounds.origin.y - px(pan.y * scale),
                                ),
                                size(px(WIDTH as f32 * scale), px(HEIGHT as f32 * scale)),
                            );
                            let corners = if zoom > 1. {
                                Corners::default()
                            } else {
                                Corners::all(px(RADIUS - 1.))
                            };
                            if compare && window.color_status().is_presenting_wide_gamut_sdr() {
                                // Same frame twice: wide gamut on the left,
                                // sRGB preview on the right. On a wide display
                                // out-of-sRGB colours (the P3 patches) differ
                                // between twins; greys must not.
                                let half = bounds.size.width / 2.;
                                let left =
                                    Bounds::new(bounds.origin, size(half, bounds.size.height));
                                let right = Bounds::new(
                                    point(bounds.origin.x + half, bounds.origin.y),
                                    size(bounds.size.width - half, bounds.size.height),
                                );
                                // The right half shows the same image region as
                                // the left (shifted left by half), so every
                                // patch on the left has its preview twin.
                                let shifted = Bounds::new(
                                    point(placed.origin.x + half, placed.origin.y),
                                    placed.size,
                                );
                                for (mask, at, content) in [
                                    (left, placed, surface.content()),
                                    (right, shifted, surface.preview_content()),
                                ] {
                                    if let Some(content) = content {
                                        window.with_content_mask(
                                            Some(ContentMask { bounds: mask }),
                                            |window| {
                                                window.paint_custom(
                                                    CustomGeometry::RoundedRect {
                                                        bounds: at,
                                                        corner_radii: corners,
                                                    },
                                                    content,
                                                );
                                            },
                                        );
                                    }
                                }
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.origin.x + half - px(0.5), bounds.origin.y),
                                        size(px(1.), bounds.size.height),
                                    ),
                                    rgb(0x000000),
                                ));
                                return;
                            }
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                if preview {
                                    if let Some(content) = surface.preview_content() {
                                        window.paint_custom(
                                            CustomGeometry::RoundedRect {
                                                bounds: placed,
                                                corner_radii: corners,
                                            },
                                            content,
                                        );
                                    }
                                } else {
                                    surface.paint(window, cx, placed, corners);
                                }
                            });
                        },
                    )
                    .size_full(),
                )
        }

        fn summary(&self) -> String {
            let stats = self.engine.stats();
            let surface = self.engine.surface().stats();
            format!(
                "{:.1}s shown: {} window frames, frame interval ms p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}; revision {} published {}, {} snapshots ({} blocked), {} dabs in {} paint passes ({} tiles), edit-to-publish ms p50 {:.2} p95 {:.2} (record p50 {:.2} = edits {:.2} + acquire {:.2} + publish encode {:.2} + finish {:.2}; present p50 {:.2}), {} submissions, {:.1} MiB GPU publish, {:.1} KiB uploaded, {} B read back, {} GPU objects, ring full {}, {} view changes; {} window, {} presentation, {}",
                self.started.elapsed().as_secs_f32(),
                self.frame_times.len() + 1,
                percentile(&self.frame_times, 0.5),
                percentile(&self.frame_times, 0.95),
                percentile(&self.frame_times, 0.99),
                percentile(&self.frame_times, 1.),
                stats.revision,
                stats.published_revision,
                stats.publishes,
                stats.publish_blocked,
                stats.dabs_applied,
                stats.paint_passes,
                stats.tiles_touched,
                self.engine.status().latency_ms[0],
                self.engine.status().latency_ms[1],
                self.engine.status().record_ms,
                self.engine.status().phase_ms[0],
                self.engine.status().phase_ms[1],
                self.engine.status().phase_ms[2],
                self.engine.status().phase_ms[3],
                self.engine.status().present_ms,
                stats.submissions,
                stats.gpu_bytes_published as f64 / (1024. * 1024.),
                stats.cpu_bytes_uploaded as f64 / 1024.,
                stats.cpu_bytes_read,
                stats.resources_created,
                surface.would_block,
                self.view_changes,
                if self.wide { "wide" } else { "standard" },
                self.presentation_label(),
                if self.engine.threaded() {
                    "engine thread"
                } else {
                    "engine on UI thread"
                },
            )
        }

        fn presentation_label(&self) -> &'static str {
            match (self.presentation, self.wide) {
                (Presentation::Auto, true) => "wide-gamut",
                (Presentation::Auto, false) => "sRGB preview (window is not wide)",
                (Presentation::Preview, _) => "sRGB preview (forced)",
            }
        }

        fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
            let row = || div().flex().flex_wrap().gap_1().items_center();
            let label = |text: &'static str| div().w(px(70.)).text_color(rgb(0x9a9a9a)).child(text);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    row()
                        .child(label("Colour"))
                        .children(COLORS.iter().enumerate().map(|(i, (_name, _, swatch))| {
                            div()
                                .id(("color", i))
                                .size(px(24.))
                                .rounded_sm()
                                .bg(rgb(*swatch))
                                .border_2()
                                .border_color(if i == self.color {
                                    rgb(0xffffff)
                                } else {
                                    rgb(0x3a3a3a)
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.color = i;
                                    cx.notify();
                                }))
                        })),
                )
                .child(
                    row()
                        .child(label("Radius"))
                        .children(RADII.iter().map(|&r| {
                            button(
                                ("radius", r as usize),
                                format!("{r:.0}px"),
                                self.radius == r,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.radius = r;
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .child(
                    row()
                        .child(label("Opacity"))
                        .children(OPACITIES.iter().map(|&o| {
                            button(
                                ("opacity", (o * 100.) as usize),
                                format!("{:.0}%", o * 100.),
                                self.opacity == o,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.opacity = o;
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .child(
                    row()
                        .child(label("Exposure"))
                        .children(EXPOSURES.iter().enumerate().map(|(i, &stops)| {
                            button(
                                ("exposure", i),
                                format!("{stops:+.1}"),
                                self.engine.exposure() == stops,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.engine.set_exposure(stops);
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .child(
                    row()
                        .child(label("Show"))
                        .child(
                            button(
                                "present-auto",
                                "Auto",
                                self.presentation == Presentation::Auto,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.presentation = Presentation::Auto;
                                cx.notify();
                            })),
                        )
                        .child(
                            button(
                                "present-preview",
                                "sRGB preview",
                                self.presentation == Presentation::Preview,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.presentation = Presentation::Preview;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    row()
                        .child(label(""))
                        .child(
                            button("demo", "Demo strokes", self.demo).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.demo = !this.demo;
                                    this.last_point = None;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(button("reset", "Reset", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.engine.reset();
                                this.inspection = None;
                                cx.notify();
                            },
                        )))
                        .child(button("fit", "Fit view", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.set_view(1., point(0., 0.));
                                cx.notify();
                            },
                        )))
                        .child(
                            button("compare", "Compare wide | sRGB", self.compare).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.compare = !this.compare;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    row()
                        .child(label("Pressure"))
                        .child(
                            button(
                                "hold",
                                format!(
                                    "Hold snapshot ({}/{})",
                                    self.held.len(),
                                    self.engine.surface().desc().slots
                                ),
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                // Like a retained old scene: the held snapshot
                                // keeps its slot until released.
                                if this.held.len() < this.engine.surface().desc().slots
                                    && let Some(content) = this.engine.surface().content()
                                {
                                    this.held.push(content);
                                }
                                cx.notify();
                            })),
                        )
                        .child(button("release", "Release", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.held.clear();
                                cx.notify();
                            },
                        ))),
                )
                .child(
                    row()
                        .child(label("Windows"))
                        .child(button("open-window", "Open second window", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.open_viewer(cx);
                                cx.notify();
                            }),
                        ))
                        .child(button("minimize", "Minimize", false).on_click(cx.listener(
                            |_, _, window, _| {
                                window.minimize_window();
                            },
                        ))),
                )
                .child(row().child(label("Failure")).child(
                    button("lose", "Lose device", self.engine.is_lost()).on_click(cx.listener(
                        |this, _, _, cx| {
                            if !this.engine.is_lost() {
                                this.lose_device();
                            }
                            cx.notify();
                        },
                    )),
                ))
        }

        fn inspection_view(&self) -> impl IntoElement {
            let stats = self.engine.stats();
            let text = match &self.inspection {
                None => "Right-click the canvas to inspect a 4×4 region.".to_string(),
                Some(found) => {
                    let p = found.pixels[0];
                    let out = published([p[0], p[1], p[2]], self.engine.exposure());
                    format!(
                        "({}, {}) at revision {}{}\nworking  linear P3 {:.4} {:.4} {:.4}  α {:.2}\npublished (exposure {:+.1}) {:.4} {:.4} {:.4}",
                        found.x,
                        found.y,
                        found.revision,
                        if found.revision == stats.revision {
                            " (current)".to_string()
                        } else {
                            format!(" (now {})", stats.revision)
                        },
                        p[0],
                        p[1],
                        p[2],
                        p[3],
                        self.engine.exposure(),
                        out[0],
                        out[1],
                        out[2],
                    )
                }
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(rgb(0x9a9a9a)).child("Inspect"))
                .children(text.lines().map(|line| div().child(line.to_string())))
                .children(self.inspect_rejected.then(|| {
                    div()
                        .text_color(rgb(0xffcc66))
                        .child("inspection busy; retry")
                }))
        }

        fn status_view(&self, window: &Window) -> impl IntoElement {
            let stats = self.engine.stats();
            let surface = self.engine.surface().stats();
            let desc = self.engine.surface().desc();
            let color = window.color_status();
            let lines = [
                format!(
                    "Window: requested {:?}, effective {:?}; showing {}",
                    color.requested(),
                    color.effective(),
                    self.presentation_label()
                ),
                format!(
                    "Engine: own {} device on {}, {}; {}×{} {:?} slots, storage writes {}",
                    BACKEND.1,
                    if self.engine.threaded() {
                        "its own thread"
                    } else {
                        "the UI thread"
                    },
                    if self.engine.gpu_sync() {
                        "GPU-side wait"
                    } else {
                        "engine waits on CPU"
                    },
                    desc.width,
                    desc.height,
                    desc.format,
                    if desc.format.supports_storage() {
                        "yes"
                    } else {
                        "no"
                    },
                ),
                format!(
                    "Transport: {TRANSPORT}; {:?}; no CPU copy of frames",
                    self.engine.surface().transport()
                ),
                format!(
                    "View: {:.2}× at ({:.0}, {:.0}) · {} view changes, presentation only (scroll pans, ⌘/Ctrl-scroll zooms)",
                    self.zoom, self.pan.x, self.pan.y, self.view_changes
                ),
                format!(
                    "Generation {}{} · recoveries {} · last replay {} dabs in {:.1} ms",
                    self.engine.generation(),
                    if self.engine.is_lost() {
                        " (device lost: showing the last frame)"
                    } else {
                        ""
                    },
                    stats.recoveries,
                    stats.replayed_dabs,
                    stats.replay_ms
                ),
                format!(
                    "Revision {} · published {} · pending dabs {} · inspections in flight {}",
                    stats.revision,
                    stats.published_revision,
                    self.engine.pending_dabs(),
                    self.engine.inspections_in_flight()
                ),
                format!(
                    "Ring {} slots: free {} / writing {} / published {} · held {} · waiting {} · ring full {} · publish deferred {}",
                    desc.slots,
                    surface.free,
                    surface.writing,
                    surface.published,
                    self.held.len(),
                    surface.waiting,
                    surface.would_block,
                    stats.publish_blocked
                ),
                format!(
                    "Work: {} dabs in {} paint passes ({} tiles touched) · {} snapshots · {} submissions",
                    stats.dabs_applied,
                    stats.paint_passes,
                    stats.tiles_touched,
                    stats.publishes,
                    stats.submissions
                ),
                format!(
                    "Bytes: GPU publish {:.1} MiB · uploaded {:.1} KiB · read back {} B · GPU objects {}",
                    stats.gpu_bytes_published as f64 / (1024. * 1024.),
                    stats.cpu_bytes_uploaded as f64 / 1024.,
                    stats.cpu_bytes_read,
                    stats.resources_created
                ),
                format!(
                    "Edit to publish: p50 {:.2} ms · p95 {:.2} ms",
                    self.engine.status().latency_ms[0],
                    self.engine.status().latency_ms[1]
                ),
            ];
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .text_color(rgb(0xb0b0b0))
                .children(
                    lines
                        .into_iter()
                        .map(|line| div().w_full().truncate().child(line)),
                )
        }
    }

    fn button(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        active: bool,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .px_2()
            .py_1()
            .rounded_md()
            .bg(if active { rgb(0x4a6fa5) } else { rgb(0x343a45) })
            .text_color(white())
            .cursor_pointer()
            .child(text.into())
    }

    impl Render for Workbench {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.wide = window.color_status().is_presenting_wide_gamut_sdr();
            let now = Instant::now();
            if let Some(last) = self.last_frame.replace(now) {
                self.frame_times
                    .push(now.duration_since(last).as_secs_f32() * 1000.);
            }
            if let Some(after) = self.minimize_after
                && !self.minimized
                && self.started.elapsed().as_secs_f32() >= after
            {
                self.minimized = true;
                window.minimize_window();
                println!(
                    "main window minimized at {:.1}s",
                    self.started.elapsed().as_secs_f32()
                );
            }
            if self.step(cx) {
                window.request_animation_frame();
            }
            div()
                .size_full()
                .bg(rgb(0x1b1b1b))
                .text_color(rgb(0xe8e8e8))
                .text_sm()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_lg().child("GPU Canvas Workbench"))
                .children(
                    self.notice
                        .clone()
                        .map(|notice| div().text_color(rgb(0xffcc66)).child(notice)),
                )
                .children(self.error.clone().map(|error| {
                    div()
                        .text_color(rgb(0xff6666))
                        .child(format!("engine error: {error}"))
                }))
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .items_start()
                        .child(
                            // Canvas with the status under it: the status
                            // lines are truncated to this column's width so
                            // changing values never re-wrap the layout.
                            div()
                                .w(px(WIDTH as f32))
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .id("canvas")
                                        .cursor_crosshair()
                                        .on_scroll(cx.listener(
                                            |this, event: &ScrollEvent, _, cx| {
                                                this.scroll_view(event);
                                                cx.stop_propagation();
                                                cx.notify();
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                                this.last_point = None;
                                                if let Some(at) = this.slot_point(event.position) {
                                                    this.stroke_to(at);
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .on_mouse_move(cx.listener(
                                            |this, event: &MouseMoveEvent, _, cx| {
                                                if event.pressed_button == Some(MouseButton::Left)
                                                    && this.last_point.is_some()
                                                    && let Some(at) =
                                                        this.slot_point(event.position)
                                                {
                                                    this.stroke_to(at);
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(|this, _: &MouseUpEvent, _, _| {
                                                this.last_point = None;
                                            }),
                                        )
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                                if let Some(at) = this.slot_point(event.position) {
                                                    this.inspect_rejected = !this.engine.inspect(
                                                        at.x.max(0.) as u32,
                                                        at.y.max(0.) as u32,
                                                    );
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(self.placement(WIDTH as f32, HEIGHT as f32, true)),
                                )
                                .child(self.status_view(window)),
                        )
                        .child(
                            div()
                                .w(px(330.))
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .text_color(rgb(0x9a9a9a))
                                        .child("Same revision, second placement"),
                                )
                                .child(self.placement(240., 150., false))
                                .child(self.controls(cx))
                                .child(self.inspection_view()),
                        ),
                )
        }
    }

    /// Prints one line when GPU recovery gives up (#119), then exits.
    ///
    /// Windows stop drawing after that, so `--run-seconds`, which runs from a
    /// frame, never fires. A timer exits instead, which also shows the event
    /// loop is still alive. Hardware test scripts match these lines.
    fn report_gpu_device_lost(cx: &mut App) {
        cx.on_gpu_device_lost(|lost, cx| {
            println!("gpu-device-lost: {}", lost.reason);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                println!("gpu-device-lost: app still running; exiting");
                cx.update(|cx| cx.quit());
            })
            .detach();
        })
        .detach();
    }

    pub fn main() -> Result<()> {
        // Backend warnings, such as device-loss recovery attempts (#119); RUST_LOG overrides.
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
        let options = Options::parse();
        ensure!((2..=8).contains(&options.slots), "slots must be 2..=8");
        crate::engine::QUEUE_UPLOADS
            .store(options.queue_uploads, std::sync::atomic::Ordering::Relaxed);
        if options.check {
            return crate::check::run(options.slots);
        }
        gpui_platform::application().run(move |cx: &mut App| {
            report_gpu_device_lost(cx);
            let bounds = Bounds::centered(None, size(px(1040.), px(800.)), cx);
            let main_slot: Rc<Cell<Option<Entity<Workbench>>>> = Rc::new(Cell::new(None));
            let main = main_slot.clone();
            cx.open_lab_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    inactive_frame_interval: inactive_frame_interval(options.throttle_inactive),
                    ..Default::default()
                },
                |window, cx| {
                    let notice = if options.sdr {
                        None
                    } else {
                        xgpui_ext_lab::negotiate_wide(window)
                    };
                    let wide = window.color_status().is_presenting_wide_gamut_sdr();
                    let engine =
                        EngineDriver::new(options.slots, !options.ui_thread_engine, Instant::now())
                            .expect("workbench engine");
                    window.set_lab_title("XGPUI GPU Canvas Workbench");
                    window.activate_window();
                    let workbench = cx.new(|_| Workbench {
                        engine,
                        color: 0,
                        radius: RADII[1],
                        opacity: OPACITIES[1],
                        presentation: Presentation::Auto,
                        wide,
                        notice,
                        canvas_bounds: Rc::new(Cell::new(Bounds::default())),
                        last_point: None,
                        inspection: None,
                        inspect_rejected: false,
                        held: Vec::new(),
                        demo: options.demo,
                        demo_step: 0,
                        error: None,
                        started: Instant::now(),
                        run_seconds: options.run_seconds,
                        frame_times: Vec::new(),
                        last_frame: None,
                        sdr: options.sdr,
                        resize_second: options.resize_second,
                        lose_after: options.lose_device_after,
                        zoom: 1.,
                        pan: point(0., 0.),
                        pan_zoom_script: options.pan_zoom,
                        compare: options.compare,
                        view_changes: 0,
                        lost_at: None,
                        throttle_inactive: options.throttle_inactive,
                        viewers: Vec::new(),
                        last_step: None,
                        last_published: 0,
                        minimize_after: options.minimize_after,
                        minimized: false,
                        quitting: false,
                    });
                    main.set(Some(workbench.clone()));
                    workbench
                },
            )
            .unwrap();
            if options.second_window
                && let Some(workbench) = main_slot.take()
            {
                workbench.update(cx, |workbench, cx| workbench.open_viewer(cx));
            }
            cx.activate(true);
        });
        Ok(())
    }
}
