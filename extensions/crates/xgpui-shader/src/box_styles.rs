//! Paint ordinary interactive elements without creating a surface or overlay.
use crate::{Paint, WindowPaintExt};
use gpui::{App, BoxPainter, PaintedBox, Painter, Styled, Window, quad, transparent_black};

struct Fill(Paint);
struct Border(Paint);

impl BoxPainter for Fill {
    fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
        let clear = transparent_black();
        let q = quad(
            a.bounds,
            a.corner_radii,
            clear,
            gpui::px(0.),
            clear,
            a.style.border_style,
        );
        w.paint_quad_with_paints(q, self.0.clone(), clear);
    }
}
impl BoxPainter for Border {
    fn is_border_visible(&self) -> bool {
        !matches!(&self.0, Paint::Native(color) if color.is_transparent())
    }

    fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
        let clear = transparent_black();
        let q = quad(
            a.bounds,
            a.corner_radii,
            clear,
            a.border_widths,
            clear,
            a.style.border_style,
        );
        w.paint_quad_with_paints(q, clear, self.0.clone());
    }
}

/// Box paints participate in the normal GPUI style cascade.
pub trait BoxStyles: Styled {
    /// Replace the fill without altering layout or shadows.
    fn background_paint(mut self, paint: impl Into<Paint>) -> Self {
        self.style().box_paint.edit().background = Some(Fill(paint.into()).into());
        self
    }
    /// Replace the border, using the resolved style's widths.
    fn border_paint(mut self, paint: impl Into<Paint>) -> Self {
        self.style().box_paint.edit().border = Some(Border(paint.into()).into());
        self
    }
    /// Replace the list before the outer shadow.
    fn paint_behind(mut self, list: Vec<Painter>) -> Self {
        self.style().box_paint.edit().behind = Some(list);
        self
    }
    /// Replace the list above the border.
    fn paint_above(mut self, list: Vec<Painter>) -> Self {
        self.style().box_paint.edit().above = Some(list);
        self
    }
    /// Use a validated frame or a self-timed BorderLoop. The layer owns its stroke width.
    #[cfg(feature = "portable-shaders")]
    fn animated_border(mut self, layer: impl BoxPainter) -> Self {
        self.style().box_paint.edit().border = Some(layer.into());
        self
    }
}
impl<T: Styled> BoxStyles for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, Edges, Overflow, Style, point, px, red, size};

    #[test]
    fn replacement_border_controls_overflow_insets() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(60.), px(40.)));
        let mut style = Style {
            overflow: point(Overflow::Hidden, Overflow::Hidden),
            border_widths: Edges::all(px(3.).into()),
            ..Default::default()
        };
        let clip = |s: &Style| s.overflow_mask(bounds, px(16.)).unwrap().bounds;
        style.box_paint.edit().border = Some(Border(red().into()).into());
        assert_eq!(clip(&style), bounds.inset(px(3.)));
        style.border_color = Some(red());
        assert_eq!(clip(&style), bounds.inset(px(3.)));
        style.box_paint.edit().border = Some(Border(transparent_black().into()).into());
        assert_eq!(clip(&style), bounds);
        style.box_paint.edit().border = Some(Painter::Native);
        assert_eq!(clip(&style), bounds.inset(px(3.)));
    }
}

#[cfg(feature = "portable-shaders")]
pub use motion::BorderLoop;

#[cfg(feature = "portable-shaders")]
mod motion {
    use super::*;
    use crate::{
        BackdropBlur,
        instanced::{AnimatedBorder, AnimatedBorderLayer, AnimatedBorderStyle},
    };
    use web_time::{Duration, Instant};
    use xgpui_curve::func::Easing;

    impl BoxPainter for BackdropBlur {
        fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
            self.paint(w, a.bounds, a.corner_radii, 1.);
        }
    }

    impl BoxPainter for AnimatedBorderLayer {
        fn is_border_visible(&self) -> bool {
            self.has_visible_stroke()
        }

        fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
            if let Err(err) = self.paint_box(w, a.bounds, a.corner_radii, 0.) {
                eprintln!("box border: {err}");
            }
        }
    }

    /// A shared configuration. Time belongs to the element and painter slot.
    #[derive(Clone)]
    pub struct BorderLoop {
        layer: AnimatedBorderLayer,
        period: Duration,
        easing: Easing,
        paused: bool,
    }
    impl BorderLoop {
        /// A linear loop. Anonymous elements display the first frame only.
        pub fn new(
            program: &AnimatedBorder,
            style: AnimatedBorderStyle,
            period: Duration,
        ) -> anyhow::Result<Self> {
            anyhow::ensure!(!period.is_zero(), "border period must be positive");
            Ok(Self {
                layer: program.layer(style, 0.)?,
                period,
                easing: Easing::Linear,
                paused: false,
            })
        }
        /// Map each turn through a curve.
        pub fn easing(mut self, easing: Easing) -> Self {
            self.easing = easing;
            self
        }
        /// Freeze the phase without counting paused time on resume.
        pub fn paused(mut self, paused: bool) -> Self {
            self.paused = paused;
            self
        }
    }

    #[derive(Default)]
    struct Clock {
        last: Option<Instant>,
        phase: f64,
    }
    impl Clock {
        fn tick(&mut self, now: Instant, period: Duration, running: bool) -> f64 {
            if running && let Some(last) = self.last {
                self.phase = (self.phase
                    + now.duration_since(last).as_secs_f64() / period.as_secs_f64())
                .fract();
            }
            self.last = running.then_some(now);
            self.phase
        }
    }
    impl BoxPainter for BorderLoop {
        fn is_border_visible(&self) -> bool {
            self.layer.has_visible_stroke()
        }

        fn paint(&self, a: &PaintedBox, w: &mut Window, cx: &mut App) {
            let visible = w.element_opacity() > 0.
                && !a.bounds.is_empty()
                && self.layer.has_visible_stroke()
                && !self
                    .layer
                    .effect_bounds(a.bounds)
                    .intersect(&w.content_mask().bounds)
                    .is_empty();
            let running = visible && !self.paused && !cx.reduce_motion();
            let phase = if a.element_id.is_some() {
                w.with_global_id(("xgpui-border", a.painter_index).into(), |id, w| {
                    w.with_element_state(id, |state: Option<Clock>, w| {
                        let mut clock = state.unwrap_or_default();
                        if running {
                            w.request_animation_frame()
                        }
                        (clock.tick(Instant::now(), self.period, running), clock)
                    })
                })
            } else {
                0.
            };
            // Tick even while hidden so resuming preserves the last visible phase.
            if !visible {
                return;
            }
            let mut frame = self.layer.clone();
            frame.phase = (self.easing.eval(phase) as f32).rem_euclid(1.);
            BoxPainter::paint(&frame, a, w, cx);
        }
    }

    #[test]
    fn pause_excludes_elapsed_time_and_wraps() {
        let now = Instant::now();
        let mut c = Clock::default();
        let mut tick = |ms, running| {
            c.tick(
                now + Duration::from_millis(ms),
                Duration::from_secs(1),
                running,
            )
        };
        assert_eq!(tick(0, true), 0.);
        assert_eq!(tick(250, true), 0.25);
        assert_eq!(tick(260, false), 0.25);
        assert_eq!(tick(10260, true), 0.25);
        assert_eq!(tick(11010, true), 0.);
    }
}
