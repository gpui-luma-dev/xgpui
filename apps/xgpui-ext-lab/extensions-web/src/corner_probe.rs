//! Opt-in browser GPU command capture for the Paint Lab benchmark.
use crate::corner_grid::{CASES, COUNT, Grid};
use gpui::{prelude::*, *};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/extensions-web/src/corner_probe.js")]
extern "C" {
    pub fn install();
    fn sample(case: &str, count: usize) -> bool;
    fn finish();
}

pub struct Probe {
    grid: Grid,
    index: usize,
}

impl Probe {
    pub fn new() -> Self {
        Self {
            grid: Grid {
                mode: CASES[0],
                image: Some(crate::media::corner_photo().expect("photo fixture")),
            },
            index: 0,
        }
    }
}

impl Render for Probe {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Read commands from the preceding presentation before recording the next.
        if self.index < CASES.len() {
            if sample(&format!("{:?}", self.grid.mode), COUNT) {
                self.index += 1;
            }
            if let Some(mode) = CASES.get(self.index) {
                self.grid.mode = *mode;
                window.request_animation_frame();
            } else {
                finish();
            }
        }
        self.grid.tiles()
    }
}
