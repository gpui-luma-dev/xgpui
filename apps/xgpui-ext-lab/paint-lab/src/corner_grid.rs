//! Identical content for native readback, timing and browser command counts.
use gpui::{prelude::*, *};
use std::sync::Arc;
use xgpui_shader::{Brush, BrushStop, SolidColor, painted};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Native,
    Painted,
    Smooth(f32),
    Mixed,
    Brush,
    Border,
    Shadows,
    Gradient,
    Pattern,
    Dashes,
    BrushDashes,
    Custom,
    Media,
}

pub const CASES: &[Mode] = &[
    Mode::Native,
    Mode::Painted,
    Mode::Smooth(0.),
    Mode::Smooth(0.6),
    Mode::Smooth(1.),
    Mode::Mixed,
    Mode::Brush,
    Mode::Border,
    Mode::Shadows,
    Mode::Gradient,
    Mode::Pattern,
    Mode::Dashes,
    Mode::BrushDashes,
    Mode::Media,
    Mode::Custom,
];

pub const COUNT: usize = 96;

pub struct Grid {
    pub mode: Mode,
    pub image: Option<Arc<dyn CustomContent>>,
}

impl Grid {
    pub fn tiles(&self) -> Div {
        let mut grid = div().size_full().bg(black());
        let brush = || {
            Brush::linear(
                90.,
                vec![
                    BrushStop::new(0., [1., 0., 0., 1.]),
                    BrushStop::new(1., [1., 1., 1., 1.]),
                ],
            )
            .unwrap()
        };
        let material = matches!(self.mode, Mode::Brush | Mode::BrushDashes).then(brush);
        for i in 0..COUNT {
            let x = px(80. * (i % 12) as f32 + 4.);
            let y = px(80. * (i / 12) as f32 + 4.);
            if self.mode == Mode::Native {
                grid = grid.child(
                    div()
                        .absolute()
                        .left(x)
                        .top(y)
                        .size(px(72.))
                        .rounded(px(18.))
                        .bg(white()),
                );
                continue;
            }
            let tile = painted()
                .absolute()
                .left(x)
                .top(y)
                .size(px(72.))
                .rounded(px(18.))
                .bg(white());
            let smooth = |tile: xgpui_shader::Painted| tile.corner_smoothing(0.6);
            grid = grid.child(match self.mode {
                Mode::Native => unreachable!(),
                Mode::Painted => tile,
                Mode::Smooth(s) => tile.corner_smoothing(s),
                Mode::Mixed => tile.corner_smoothing(if i % 2 == 0 { 0.6 } else { 1. }),
                Mode::Brush => smooth(tile).bg_brush(material.clone().unwrap()),
                Mode::Border => smooth(tile).border_2().border_color(black()),
                Mode::Shadows => smooth(tile).shadow(vec![
                    BoxShadow::new(px(1.), px(1.), white()).blur_radius(px(1.)),
                    BoxShadow::new(px(0.), px(-2.), black())
                        .blur_radius(px(2.))
                        .inset(),
                ]),
                Mode::Gradient => smooth(tile).bg(linear_gradient(
                    90.,
                    linear_color_stop(rgb(0xff0000), 0.),
                    linear_color_stop(white(), 1.),
                )),
                Mode::Pattern => smooth(tile).bg(checkerboard(white(), 8.)),
                Mode::Dashes => smooth(tile)
                    .border_2()
                    .border_dashed()
                    .border_color(black()),
                Mode::BrushDashes => smooth(tile)
                    .border_2()
                    .border_dashed()
                    .border_brush(material.clone().unwrap()),
                Mode::Custom => smooth(tile).bg_paint(Arc::new(SolidColor::new([1.; 4]).unwrap())),
                Mode::Media => smooth(tile).bg_paint(self.image.clone().unwrap()),
            });
        }
        grid
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.tiles()
    }
}
