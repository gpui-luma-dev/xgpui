//! A release-mode CPU benchmark on the GPUI test platform, with real Parley
//! fonts, shaping, frame caches, and virtualized rows. No display is required.
use gpui::{
    AnyElement, App, Context, FontFallbacks, ScrollStrategy, SharedString, TestAppContext,
    TestDispatcher, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use std::{cell::RefCell, ops::Range, rc::Rc, sync::Arc, time::Instant};

const ROWS: usize = 5000;
const VISIBLE: usize = 24;
const ROW_HEIGHT: f32 = 40.;
const STEP: usize = 8;
const WARMUP: usize = 5;
const FRAMES: usize = 120;

#[derive(Clone, Copy, Debug)]
enum Path {
    Flat,
    Provider,
    Typeset,
}

impl Path {
    fn element(self, text: SharedString) -> AnyElement {
        match self {
            Self::Flat | Self::Provider => text.into_any_element(),
            Self::Typeset => xgpui_parley::typeset(text).into_any_element(),
        }
    }
}

struct Table {
    rows: Rc<Vec<[SharedString; 3]>>,
    path: Path,
    scroll: UniformListScrollHandle,
    visible: Rc<RefCell<Range<usize>>>,
}

impl Render for Table {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut font = gpui::font("IBM Plex Sans");
        font.fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Noto Sans Hebrew".into(),
            "Noto Sans Arabic".into(),
        ]));
        let rows = self.rows.clone();
        let visible = self.visible.clone();
        let path = self.path;
        div()
            .font(font)
            .text_size(px(14.))
            .line_height(px(18.))
            .child(
                uniform_list("table", rows.len(), move |range, _, _| {
                    *visible.borrow_mut() = range.clone();
                    range
                        .map(|ix| {
                            let [label, description, summary] = &rows[ix];
                            div()
                                .flex()
                                .h(px(ROW_HEIGHT))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w(px(100.))
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .child(path.element(label.clone())),
                                )
                                .child(
                                    div()
                                        .w(px(220.))
                                        .flex_none()
                                        .child(path.element(description.clone())),
                                )
                                .child(
                                    div()
                                        .w(px(160.))
                                        .flex_none()
                                        .truncate()
                                        .child(path.element(summary.clone())),
                                )
                        })
                        .collect()
                })
                .track_scroll(&self.scroll)
                .w(px(480.))
                .h(px(ROW_HEIGHT * VISIBLE as f32)),
            )
    }
}

fn measure(path: Path, rows: Rc<Vec<[SharedString; 3]>>) -> Vec<f64> {
    let backend = super::layout_cost::parley();
    backend.set_layout_error_handler(Arc::new(move |error| panic!("{path:?}: {error:#}")));
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, backend.clone());
    cx.update(|cx: &mut App| match path {
        Path::Flat => {}
        Path::Provider => xgpui_parley::install_text_layout(backend, cx),
        Path::Typeset => xgpui_parley::typeset::install(backend, cx),
    });
    let scroll = UniformListScrollHandle::new();
    let visible = Rc::new(RefCell::new(0..0));
    let (_, visual) = cx.add_window_view(|_, _| Table {
        rows,
        path,
        scroll: scroll.clone(),
        visible: visible.clone(),
    });
    let mut samples = Vec::with_capacity(FRAMES);
    for frame in 0..WARMUP + FRAMES {
        let first = frame * STEP;
        scroll.scroll_to_item_strict(first, ScrollStrategy::Top);
        let ms = visual.update(|window, cx| {
            window.refresh();
            let start = Instant::now();
            window.draw(cx).clear(cx);
            start.elapsed().as_secs_f64() * 1000.
        });
        assert_eq!(
            *visible.borrow(),
            first..first + VISIBLE,
            "{path:?} frame {frame}"
        );
        if frame >= WARMUP {
            samples.push(ms);
        }
    }
    samples.sort_by(f64::total_cmp);
    samples
}

#[test]
#[ignore = "timing; run with just text scrolling-table"]
fn scrolling_table_cost() {
    // Generate once, outside timing, and share the exact strings across cases.
    let rows = Rc::new(
        super::workload::corpus(ROWS)
            .into_iter()
            .enumerate()
            .map(|(i, summary)| {
                let description = [
                    "Revenue report for the northern region",
                    "דוח הכנסות לאזור הצפון",
                    "تقرير الإيرادات للمنطقة الشمالية",
                ][i % 3];
                [
                    format!("ID {i:05}").into(),
                    format!("{description} · {i}").into(),
                    summary,
                ]
            })
            .collect(),
    );
    println!(
        "{} {} release={} | {ROWS} rows, {VISIBLE} visible, {STEP} rows/frame, {WARMUP} warm-up + {FRAMES} measured frames | CPU draw (ms)",
        std::env::consts::OS,
        std::env::consts::ARCH,
        !cfg!(debug_assertions)
    );
    for path in [Path::Flat, Path::Provider, Path::Typeset] {
        let times = measure(path, Rc::clone(&rows));
        println!(
            "{path:?}: p50 {:.3}  p95 {:.3}",
            times[(FRAMES * 50).div_ceil(100) - 1],
            times[(FRAMES * 95).div_ceil(100) - 1]
        );
    }
}
