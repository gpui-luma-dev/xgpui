#[cfg(target_feature = "atomics")]
compile_error!(
    "extensions-web must be built without atomics; browser GPU handles stay on one thread"
);

use gpui::{prelude::*, *};
use gpui_web::{WebBackendPreference, WebPlatform};
use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};

// Share the native lab's editor, including its UTF-16/IME bridge and BiDi geometry.
#[path = "../../text-lab/src/axes.rs"]
mod axes;
// The desktop text lab's right-to-left view, unchanged (#341).
#[path = "../../text-lab/src/bidi.rs"]
mod bidi;
mod brushes;
mod canvas;
mod color;
mod color_samples;
mod color_tasks;
mod color_tasks_model;
#[path = "../../paint-lab/src/corners.rs"]
mod corners;
#[path = "../../paint-lab/src/corner_grid.rs"]
mod corner_grid;
mod corner_probe;
mod curve;
mod font_controls;
mod hermite;
mod italy;
mod media;
#[path = "../../text-lab/src/paragraph.rs"]
mod paragraph;
mod rich_paragraph;
#[allow(dead_code)]
#[path = "../../text-lab/src/samples.rs"]
mod samples;
mod shader;
mod svg;
#[path = "../../../web-support/tiled_demo.rs"]
mod tiled_demo;
#[path = "../../shader-examples/src/typography.rs"]
mod typography;

const PLEX: &[u8] = include_bytes!(
    "../../../../gpui/crates/gpui_platform_web/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"
);

thread_local! {
    static APPLICATION: RefCell<Option<ApplicationHandle>> = const { RefCell::new(None) };
}

/// Identifies the compiled module independently of its HTML loader.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn demo_build_id() -> String {
    option_env!("XGPUI_WEB_BUILD_ID")
        .unwrap_or("unversioned")
        .into()
}

/// Keep the visible behavior label tied to the running module.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn demo_behavior(demo: &str) -> String {
    match demo {
        "canvas" => "Spatial canvas: 10k/100k cards • BVH culling • selection, snapping and minimap",
        "mandelbrot" => "CPU Mandelbrot: shared f64 math • progressive bounded browser slices • pointer-anchored zoom",
        "media-tiles" => "72 MP tiled canvas: progressive preview • bounded immutable pages • viewport selection",
        "media-float" => "RGBA16F: supplied linear P3 pixels • explicit clipped sRGB preview",
        "media-filters" => {
            "Media adjustments: linear exposure and vignette • encoded filter comparison • shared source"
        }
        "mipmaps" => "Mipmapping: native atlas versus dedicated trilinear source texture",
        "path-effects" => "Path effects: contour trim and dash before native tessellation",
        "typography" => {
            "Typography: gradient, glow and shadow • kinetic glyphs with an unchanged source"
        }
        "svg" => "SVG: independent views • sharp / texture zoom • no worker",
        "font-controls" => "Variable fonts: weight, width, slant, optical size • Parley shaping and rasterization in Wasm",
        "parley" => "Parley: editable paragraphs • alignment, styled spans, inline objects and glyphs",
        "bidi" => "Right to left: GPUI labels, styled runs and paragraphs • Parley in Wasm",
        "corners" => "Continuous corners: G² reference, shadows, brushes and media",
        "brushes" => "Brushes: universal fills, noise, glyphs and paths",
        "hermite" => "Hermite: live 2×2 / 3×3 mesh editor • points and tangent vectors",
        "curve" => "Curves: mesh wires, GPU spine field, node modes, series, easing, squircles and fitted strokes",
        "layers" => "Layers: subtree filters, blending and blur",
        "shader" => "Shader: gradients, paths and animation",
        "chromaticity" => "Chromaticity: gamut simulation and mapping • sRGB preview",
        "pixel-metadata" => "Pixels + metadata: named/ICC interpretation and actual CPU FP16 • sRGB preview",
        "italy" => "Italy photos: original browser color management • Rust/Wasm clipped sRGB previews",
        "color" => "Color / Gamut: interpolation and mapping • sRGB preview",
        _ => "Unknown demo",
    }
    .into()
}

fn main() {
    console_error_panic_hook::set_once();
    gpui_web::init_logging();
    if let Err(error) = launch() {
        web_sys::console::error_1(&format!("Extension demo: {error:#}").into());
        panic!("Extension demo: {error:#}");
    }
}

fn launch() -> anyhow::Result<()> {
    let search = web_sys::window()
        .unwrap()
        .location()
        .search()
        .map_err(|error| anyhow::anyhow!("read URL: {error:?}"))?;
    let parameters: Vec<_> = search.trim_start_matches('?').split('&').collect();
    // Profiled DOM images use the browser's color-managed presentation rather
    // than the GPUI canvas, which currently presents only sRGB on the web.
    if parameters.contains(&"demo=italy") {
        return Ok(());
    }
    let backend = if parameters.contains(&"backend=webgpu") {
        WebBackendPreference::WebGpu
    } else if parameters.contains(&"backend=webgl") {
        WebBackendPreference::WebGl
    } else {
        WebBackendPreference::Auto
    };
    let canvas = parameters.contains(&"demo=canvas");
    let mandelbrot = parameters.contains(&"demo=mandelbrot");
    let typography = parameters.contains(&"demo=typography");
    let font_controls = parameters.contains(&"demo=font-controls");
    let parley = parameters.contains(&"demo=parley");
    let rich_panel = parameters.iter().find_map(|p| {
        p.strip_prefix("panel=")
            .and_then(rich_paragraph::RichParagraph::from_name)
    });
    let bidi = parameters.contains(&"demo=bidi");
    let svg = parameters.contains(&"demo=svg");
    let color = parameters.contains(&"demo=color");
    let chromaticity = parameters.contains(&"demo=chromaticity");
    let metadata = parameters.contains(&"demo=pixel-metadata");
    let corners = parameters.contains(&"demo=corners");
    let probe = corners && parameters.contains(&"probe=1");
    if probe {
        corner_probe::install();
    }
    let brushes = parameters.contains(&"demo=brushes");
    let layers = parameters.contains(&"demo=layers");
    let tiled = parameters.contains(&"demo=media-tiles");
    let hermite = parameters.contains(&"demo=hermite");
    let curve = parameters.contains(&"demo=curve");
    let curve_panel = parameters
        .iter()
        .find_map(|p| p.strip_prefix("panel=").and_then(curve::Panel::from_name))
        .unwrap_or_default();
    let media_mode = if parameters.contains(&"demo=media-float") {
        Some(media::Mode::FloatImages)
    } else if parameters.contains(&"demo=media-filters") {
        Some(media::Mode::Filters)
    } else if parameters.contains(&"demo=mipmaps") {
        Some(media::Mode::Mipmaps)
    } else if parameters.contains(&"demo=path-effects") {
        Some(media::Mode::Paths)
    } else {
        None
    };
    // These demos need no worker pool or shared Wasm memory.
    let platform = Rc::new(WebPlatform::new_with_backend(false, backend));
    let http = Arc::new(platform.fetch_http_client());
    let mut font_demo = None;
    // The paragraph demo calls the Parley extension directly, so keep its typed handle.
    let mut parley_text = None;
    let app = if parley || font_controls || bidi {
        let mut fonts = parley::FontContext::new();
        for data in std::iter::once(PLEX).chain(paragraph::FONTS).chain(
            rich_panel
                .filter(|_| parley)
                .and_then(|panel| panel.fixture()),
        ) {
            fonts
                .collection
                .register_fonts(parley::fontique::Blob::new(Arc::new(data.to_vec())), None);
        }
        // Wasm has no system fallback lists, so text without explicit fallbacks
        // (plain GPUI labels) would show missing glyphs for these scripts.
        for (script, family) in [
            (*b"Hebr", "Noto Sans Hebrew"),
            (*b"Arab", "Noto Sans Arabic"),
        ] {
            let id = fonts
                .collection
                .family_id(family)
                .ok_or_else(|| anyhow::anyhow!("bundled {family} is not registered"))?;
            fonts.collection.append_fallbacks(
                parley::fontique::Script::from_bytes(script),
                std::iter::once(id),
            );
        }
        if font_controls {
            for data in [samples::FLEX, samples::INTER] {
                fonts
                    .collection
                    .register_fonts(parley::fontique::Blob::new(Arc::new(data.to_vec())), None);
            }
        }
        let text_system = Arc::new(xgpui_parley::ParleyTextSystem::new(fonts, "IBM Plex Sans")?);
        if font_controls {
            font_demo = Some(font_controls::Prepared::new(&*text_system)?);
        }
        parley_text = Some(text_system.clone());
        Application::with_platform_and_text_system(platform, text_system)
    } else {
        let app = Application::with_platform(platform);
        app.text_system().add_fonts(vec![Cow::Borrowed(PLEX)])?;
        app
    }
    .with_http_client(http);

    let reduced_motion = web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|query| query.matches());
    let handle = app.run_embedded(move |cx| {
        cx.set_reduce_motion(reduced_motion);
        let options = WindowOptions::default();
        if canvas || mandelbrot {
            cx.open_window(options, |window, cx| {
                cx.new(|cx| canvas::CanvasDemo::new(mandelbrot, window, cx))
            })
            .expect("open canvas demo");
        } else if font_controls {
            cx.open_window(options, |_, cx| {
                cx.new(|cx| {
                    font_controls::FontDemo::new(
                        font_demo.take().expect("prepared font inspector"),
                        cx,
                    )
                })
            })
            .expect("open font-controls demo");
        } else if let Some(panel) = rich_panel.filter(|_| parley) {
            xgpui_parley::typeset::install(parley_text.take().expect("Parley text system"), cx);
            cx.open_window(options, |_, cx| cx.new(|_| panel))
                .expect("open rich paragraph demo");
        } else if parley {
            let timings = paragraph::measure(cx.text_system().clone(), 5)
                .expect("paragraph layout diagnostics");
            cx.open_window(options, |window, cx| {
                let parley = parley_text.take().expect("Parley text system");
                let view = cx.new(|cx| paragraph::ParagraphLab::new(timings, parley, cx));
                window.focus(&view.focus_handle(cx), cx);
                view
            })
            .expect("open Parley demo");
        } else if bidi {
            cx.open_window(options, |window, cx| {
                let parley = parley_text.take();
                let view = cx.new(|cx| bidi::BidiLab::new("Parley / Wasm".into(), parley, cx));
                window.focus(&view.focus_handle(cx), cx);
                view
            })
            .expect("open right-to-left demo");
        } else if tiled {
            cx.open_window(options, |_, cx| cx.new(|_| tiled_demo::TiledDemo::new()))
                .expect("open tiled canvas");
        } else if let Some(mode) = media_mode {
            cx.open_window(options, |_, cx| {
                cx.new(|_| media::MediaDemo::new(mode).expect("generated media fixture"))
            })
            .expect("open media demo");
        } else if typography {
            cx.open_window(options, |window, cx| {
                cx.new(|cx| typography::TypographyDemo::new(window, cx))
            })
            .expect("open typography demo");
        } else if curve {
            cx.open_window(options, |_, cx| {
                cx.new(|_| curve::CurveLab::new(curve_panel))
            })
            .expect("open curve demo");
        } else if hermite {
            cx.open_window(options, |_, cx| cx.new(|_| hermite::HermiteDemo::new()))
                .expect("open Hermite editor");
        } else if probe {
            cx.open_window(options, |_, cx| cx.new(|_| corner_probe::Probe::new()))
                .expect("open corner command probe");
        } else if corners {
            cx.open_window(options, |_, cx| cx.new(|_| corners::CornersLab::new()))
                .expect("open corner lab");
        } else if brushes || layers {
            cx.open_window(options, |_, cx| cx.new(|_| brushes::BrushDemo::new(layers)))
                .expect("open brush gallery");
        } else if chromaticity || metadata {
            cx.open_window(options, |_, cx| {
                cx.new(|_| color_tasks::ColorTasks::new(metadata))
            })
            .expect("open color task demo");
        } else if color {
            cx.open_window(options, |_, cx| cx.new(|_| color::ColorDemo::new()))
                .expect("open color demo");
        } else if svg {
            cx.open_window(options, |_, cx| {
                cx.new(|cx| svg::SvgDemo::new(cx).expect("bundled SVG samples"))
            })
            .expect("open SVG demo");
        } else {
            cx.open_window(options, |_, cx| cx.new(|_| shader::ShaderDemo::new()))
                .expect("open shader demo");
        }
        cx.activate(true);
    });
    APPLICATION.with(|cell| *cell.borrow_mut() = Some(handle));
    Ok(())
}
