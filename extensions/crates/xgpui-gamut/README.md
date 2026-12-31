# xgpui-gamut

Wide-gamut color extension for **xgpui**. Draw explicit linear Display P3 SDR
content alongside ordinary sRGB controls, without changing the color meaning
of existing UI paints.

## Dependencies

```toml
[dependencies]
gpui = { package = "xgpui", version = "10.0.0" }
xgpui-gamut = "0.12.0"
```

## Enable wide content

Request wide-gamut SDR on the window outside drawing, then use a `WideColor`
producer. `xgpui-shader` supplies optional `painted()` container ergonomics:

```rust,ignore
use gpui::{prelude::*, *};
use std::sync::Arc;
use xgpui_gamut::WideColor;
use xgpui_shader::painted;

window.set_color_mode(WindowColorMode::WideGamutSdr)?;
let red = Arc::new(WideColor::linear_p3([1., 0., 0., 0.5])?);

painted()
    .w(px(320.)).h(px(240.))
    .bg_paint(red)
    .child("Normal sRGB controls")
```

Add `xgpui-shader = "0.11.0"` for that container example. The default producer can
also be used without the shader extension. Inspect the window's reported color
status; requesting wide output is not proof that the display is presenting it.

## Instanced fills and gradients

Enable `instanced` for `instanced::WidePainter` and `WideGradient`. This feature
adds a dependency on `xgpui-shader` and draws supported solids/gradients directly
in the host render pass. The default `WideColor` producer retains its texture
preparation path.

For a window presenting wide SDR, set the background on the styled element
with `tile.style().box_paint.edit().background = Some(painter.color_background(&color))`
or use `painter.gradient_background(&gradient)`. Both use the receiving
box’s four corner radii, clip and opacity. Keep the sRGB fallback when
wide presentation is unavailable. See `just gamut instanced-gradient`
and `just color`.

CPU conversions, gamut mapping and gradient sampling come from `xgpui-color`.
GPU adapters have their own finite-value and geometry limits; CPU color values
are not automatically valid upload parameters.

## Platform limits

Native targets include macOS Metal, Windows D3D11 and Linux Wayland.
On Wayland the renderer uses an advertised Display P3 swapchain or a
compositor-approved P3 description with a gamma 2.2 transfer function.
The renderer decodes sRGB controls and blends them with wide content in
premultiplied extended linear Display P3 (RGBA16Float). Blur and opacity
operate before the final pass, which clips straight RGB to P3, encodes the
negotiated transfer function and applies the surface alpha convention.
The output remains 8-bit SDR. With test support, `render_to_linear_p3`
captures the working values while `render_to_image` produces an sRGB preview.
X11 and unsupported compositors keep the default presentation. HDR and
physical display calibration are outside this contract.

Use matching versions of the renderer and shader extension. The instanced
WGSL wrapper reads the host encoding flags to convert shader results.
The active mode reports the buffer encoding. The display hint compares the
compositor-reported primary triangle area against sRGB with a 5% margin.
Missing profile information yields `None`.

On macOS and Windows, wide windows can be transparent or blurred. Windows
also supports Mica. Existing shaders and sRGB paints retain their color meaning.

## Guides and examples

- [Window color requests, status and backend contract](https://xgpui.dev/high-gamut-windows.html)
- [Instanced wide fills and gradients](https://xgpui.dev/instanced-wgsl-v2.html#reusable-wide-fills-and-gradients)
- [Gamut lab and validation](https://github.com/gpui-luma-dev/xgpui/blob/main/apps/xgpui-ext-lab/gamut-lab/README.md)

From the repository root, run `just gamut` for the native comparison app.

## GPUI public API changes: additions and compatibility

Use this crate with xgpui's matching framework packages. Its integration depends
on [xgpui's GPUI API changes](https://xgpui.dev/gpui-public-api.html#added-opt-in-window-presentation).
See the [compatibility guide](https://xgpui.dev/high-gamut-windows.html#gpui-public-api-changes-additions-and-compatibility)
for additions, affected public types and migration requirements.

## Project

[Repository](https://github.com/gpui-luma-dev/xgpui) · [Release preparation](https://xgpui.dev/releasing.html) ·
[Website](https://xgpui.dev/). Licensed under Apache-2.0.

This extension is versioned independently of xgpui and the upstream GPUI baseline.
