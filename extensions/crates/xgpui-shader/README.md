# xgpui-shader

Shader and paint extension for **xgpui**. Add gradients, procedural brushes,
custom WGSL shaders and composited effects to ordinary styled UI elements.
GPUI continues to own layout, input and scene composition.

## Dependencies

```toml
[dependencies]
gpui = { package = "xgpui", version = "10.0.0" }
xgpui-shader = { version = "0.11.1", features = ["portable-shaders"] }
```

## Painting an interactive box

In this checkout, import `BoxStyles` to replace a fill or border on any
`Styled` element. A border paint uses the layout border widths. It can
draw without a native border color. For clipped overflow, the replacement
determines whether to inset children by the layout border widths. A custom
painter can return false from `BoxPainter::is_border_visible` for a known
transparent border.

When implementing a custom `Styled` element, wrap its contents in
`Style::paint_with_id` during paint, passing the current element ID.
Apply element opacity around the call and overflow clipping around the
contents. Anonymous elements can use `Style::paint`. Implementing `Styled`
alone only stores the refinements.

```rust,ignore
use gpui::{prelude::*, *};
use xgpui_shader::{BoxStyles, BorderLoop, instanced::AnimatedBorder};
use std::time::Duration;

// Keep the compiled program in view state.
let program = AnimatedBorder::new()?;
let motion = BorderLoop::new(&program, Default::default(), Duration::from_millis(2500))?;
div().id("generate").rounded_full().px_6().py_3()
    .bg(rgb(0xffffff)).animated_border(motion.paused(paused))
    .child("Generate")
```

With `portable-shaders`, the animated layer supplies its own stroke width.
Use a stable element ID for a running loop. Anonymous boxes show a static
frame. Each element and painter position keeps its own phase. Pause or
reduced motion freezes it. Empty boxes, zero effective opacity and fully
clipped effects suspend the clock and frame requests. A visible glow keeps
the loop active. The default easing is linear. To synchronize
with an external clock, pass `program.layer(style, phase)?` directly.

Use `paint_behind` for backdrop blur and `paint_above` for rings. A hover
refinement replaces a list in full. See `just paint box` for an external
ring implementation and `just shader borders` for a fixed-frame comparison.

## Brushes and gradients

Use `painted()` as a styled container with brush backgrounds and borders:

```rust,ignore
use gpui::{prelude::*, *};
use xgpui_shader::{painted, Brush, BrushStop};

let fill = Brush::linear(45., vec![
    BrushStop::new(0., [0.1, 0.3, 1., 1.]),
    BrushStop::new(1., [1., 0.5, 0.1, 1.]),
])?;

painted()
    .w(px(240.)).h(px(160.))
    .rounded(px(24.))
    .bg_brush(fill)
    .child("Ordinary xgpui children")
```

Brushes support solid, linear, radial, freeform and Hermite mesh fills, plus
optional noise and blend modes. Retain brushes in view state and reuse them
across renders. Ordinary brush colors use encoded-sRGB SDR values; wide-gamut
output has a separate explicit contract. `ShaderProgram::new_linear_p3` and
`new_linear_rec2020` declare bounded linear SDR producer primaries; native wrappers
convert into extended composition primaries after source clamping. Metal captures
and normal blending retain extended channels. Artistic blend modes retain bounded
operand definitions. Native wide output is rejected by wgpu/browser hosts.

### Freeform rotation and stretch (unreleased)

Use the workspace crate with `portable-shaders` for this example.
`Brush::freeform` and existing `BrushPoint` values remain unchanged.

```rust
use xgpui_shader::{Brush, BrushPoint};

let mut points = [
    BrushPoint::new([0.25, 0.3], [1., 0.2, 0., 1.]).transformed(30., 3.),
    BrushPoint::new([0.75, 0.7], [0., 0.4, 1., 1.]).transformed(0., 1.),
];
let fill = Brush::freeform_transformed(&points)?;
points[0].stretch = 1.;
let preview = Brush::freeform_interactive(&points)?;
```

Pass 1–16 points. Positions and straight-alpha encoded-sRGB components must
be finite in `[0, 1]`. Separate centers by at least 0.0001 in normalized
receiver coordinates. Angles are finite clockwise degrees from the right.
Stretch accepts 1/9 through 9 inclusive. At 1 the angle has no effect.
The brush constructors return an error on invalid input.

For static content, `freeform_transformed` uses the ordinary program when
every point is circular. During edits, use `freeform_interactive` for every
frame, including neutral frames. Keep the previous brush until its replacement
is ready. With four or more points, changing positions or colors can compile
a new program. Angle and stretch edits reuse the live program.

See the [brush guide](https://xgpui.dev/brushes.html)
for stop limits, coordinates, interpolation, noise and mesh examples.

## Continuous corners

Enable `portable-shaders` and set a radius and smoothing on `Painted`.

```rust,ignore
use gpui::{prelude::*, *};
use xgpui_shader::painted;

painted()
    .size(px(200.))
    .rounded(px(32.))
    .corner_smoothing(0.6)
    .bg(rgb(0x252525))
    .border_1()
    .border_color(rgb(0x454545))
    .child("Continuous corners")
```

The curve follows the G² cubic and arc construction in
`xgpui_curve::shape::Squircle`. Each corner can use up to half the shorter
side. The transition shortens first, then the radius shrinks. Finite values
clamp to 0–1. Zero, non-finite values and omitting the builder keep the
existing paint path. The setting affects only this surface's decorations.
Native `div()`, `img()`, descendant clipping and hit testing stay unchanged.

`Painted` captures its base style when it builds the element. Native
`.hover(...)` and `.active(...)` refinements on a surrounding `div()` do
not update the smoothed decorations. Resolve hover and pressed colors in
view state and rebuild `Painted` with the selected fill and border.

- Solid colors and brushes use an instanced WGSL shader. Uniform borders
  follow the surface normal. Unequal widths blend by the squared components
  of the normal. Ordinary box shadows support per-corner radii. Their blur
  approximates Gaussian coverage along the normal, so tight bends and large
  blurs can differ from a full 2D convolution. Programmable shadow and animated
  border layers still require a uniform radius.
- Native patterns and gradients, dashed outlines and custom producers use
  path coverage. Dashes follow flattened contour length with equal dash and
  gap lengths of three times the widest edge (minimum three device pixels).
  Dashed `.border_brush(...)` uses this path at every smoothing level,
  including zero, omitted smoothing and the circular backdrop fallback.
  Square corners intersect the two inset edges. Thick borders collapse
  folded inner strips where the corner runs out of room.
  Custom coverage can require a mask pass. Prefer a brush for animated fills.
  Use `.bg_paint(Arc::new(media_image))` with a retained `xgpui_media::MediaImage`
  to stretch the image to the surface. Request frames while uploading. This
  adapter does not supply the atlas image element's object-fit or animation.
- A surface with `.backdrop_blur(...)` keeps **all** its decorations circular.
  The shared backdrop program receives four radii and no smoothing parameter.
  Two otherwise identical blurred cards at 0 and 0.6 therefore use the same
  contour. A separate program per value cannot coexist in one backdrop pass.
  Track backdrop smoothing in [#628](https://github.com/gpui-luma-dev/xgpui/issues/628)
  and descendant clipping in [#37](https://github.com/gpui-luma-dev/xgpui/issues/37).

Try `just paint corners` or see the [Paint Lab checks](../../../apps/xgpui-ext-lab/paint-lab/README.md#continuous-corners).
No core GPUI changes or migration are required.

## Text fills

`painted().text_brush(brush)` fills monochrome glyphs with a brush. Emoji retain
their native color rendering. Background, border and text fills share the same
brush types.

## Backdrop and layer effects

Choose the effect according to what should be filtered:

| API | Applies to |
| --- | --- |
| `backdrop_blur(BackdropBlur::new(px(16.))?)` | Content behind the surface; its children stay sharp. |
| `layer_effect(LayerEffect::opacity(0.5)?)` | The completed subtree, including overlapping children. |
| `LayerEffect::grayscale`, `saturation`, `brightness`, `contrast`, `invert` | Color adjustment of the captured subtree. |
| `LayerEffect::blend` | Blending the subtree with the destination. |
| `LayerEffect::blur` | Bounded blur of the subtree. |

Layer filters can be combined. Blur is bounded and clipped; it is not an
unlimited image-processing surface. See the
[paint and effect guide](https://xgpui.dev/extension-paints.html)
for composition order, bounds and caching behavior.

## Path rendering

`brush.prepare_path(&path)?` creates a retained `DirectPath` for repeated drawing.
`paint_path` uses direct coverage where supported and falls back to native
coverage. `paint_path_direct` requests the strict direct route; its geometry
and complexity limits are documented in the
[path contract](https://xgpui.dev/brushes.html).

## Custom shaders, shadows and borders

Use `shader_paint::ShaderProgram::new` for reflected shader paints integrated
with backgrounds, borders and paths. Use `instanced::ShaderProgram<T>::new` for
typed WGSL programs drawn in the host render pass.
See [choosing a rendering model and migrating old names](https://xgpui.dev/shader-models.html)
for parameter limits, backend coverage and migration from the removed beta API names.

The `instanced` module draws typed WGSL programs in the host render pass.
`ShadowPainter` adds programmable rounded-box shadows; `AnimatedBorder` provides
two highlights traveling clockwise from opposite points on the stroke.
Phase and trail are fractions of the rounded rectangle’s centerline perimeter.
Linear phase gives constant speed along straight edges and circular corners.
For smoothed surfaces the timing follows the underlying circular corners.
Use `BorderLoop` for automatic timing or supply a phase to `AnimatedBorder::layer`. See [instanced WGSL](https://xgpui.dev/instanced-wgsl-v2.html)
for complete programs, parameter layouts and backend limits.

## Selectable typography

`typography::SelectableText` supports retained, read-only single-line LTR text,
selection, copy, accessibility, and typewriter/wave/scramble effects. It works
without `portable-shaders`; brush fills and glyph shadows require that feature.
See the [typography guide](https://xgpui.dev/typography.html)
for its supported Unicode subset and editing limits.

## Features and examples

| Feature | Purpose |
| --- | --- |
| `portable-shaders` | Brushes, layer effects, typed instanced shaders and portable shader paints. |
| `wgpu` | Optional wgpu backend adapters. |

Backend support varies by API; consult the guides for Metal, D3D11 and wgpu
coverage. From the repository root:

```sh
just paints
just shaders
```

The [paint lab](https://github.com/gpui-luma-dev/xgpui/blob/main/apps/xgpui-ext-lab/paint-lab/README.md) and
[shader lab](https://github.com/gpui-luma-dev/xgpui/blob/main/apps/xgpui-ext-lab/shader-examples/README.md)
cover native demos and the browser companion builds.

## GPUI public API changes: additions and compatibility

Use this crate with xgpui's matching framework packages. Its integration depends
on [xgpui's GPUI API changes](https://xgpui.dev/gpui-public-api.html#altered-existing-public-types--source-compatibility-risks).
See the [compatibility guide](https://xgpui.dev/extension-paints.html#gpui-public-api-changes-additions-and-compatibility)
for additions, affected public types and migration requirements.

## Project

[Repository](https://github.com/gpui-luma-dev/xgpui) · [Release preparation](https://xgpui.dev/releasing.html) ·
[Website](https://xgpui.dev/). Licensed under Apache-2.0.

The [extension version](Cargo.toml) is independent of the xgpui framework
version and the upstream GPUI baseline.
