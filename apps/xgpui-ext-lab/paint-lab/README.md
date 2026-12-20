# paint-lab

Native Metal / Windows D3D11 app proving that one extension producer can paint different GPUI
shapes. The three examples are a rounded background with normal GPUI children,
a rounded dashed border, and a curved path fill. Effects live in xgpui-shader;
GPUI owns coverage, clipping, ordering and opacity. The app offers Hermite mesh
and multi-stop linear, radial, conic and diamond
producers. Animation changes immutable snapshots in application state; the
renderer has no animation clock.

Run from the repository root with `just paint`. Select a gradient type in the first row (radial is the
default). Controls animate/pause the shared producer, switch to native
white coverage, set inherited opacity to 50%, and clip each example without
resizing its paint field. The default window is 1500x940 logical pixels and the
three sources are 320x240. Shadows, glyph paints and explicit shared coordinate
rectangles are not part of this milestone.

## Continuous corners

Open `just paint corners`, or choose **Paints / gradients → Continuous corner
smoothing** in `just labs`. The browser gallery offers the same controls at
`/examples/extensions/?demo=corners` after `just extensions-web build`.

- Drag smoothing to zero. Both cards should match. At 0.6 and 1, compare the
  amber CPU outline to the GPU fill. The comb shows the curvature change near
  the straight edges. Toggle the reference off to inspect the shadows.
- Sweep the radius through 80–130 px. The transition should shorten smoothly
  as the short edge runs out of space. Mixed radii leave one square corner.
  Try thin and thick borders and toggle dashes. Check all four edges for gaps.
- The lower row shows a solid fill, unequal widths, a dashed outline and a
  path-masked photo. The lower samples use 55% of the selected radius.

Run `just paint corners-bench --frames 300` and repeat with `--wgpu`. The
96-tile scene compares native quads, unmodified Painted, zero smoothing,
0.6, 1.0 and the dash and custom paths. It verifies exact zero-mode readbacks
and reports scene batches and mean renderer submission time including one
final synchronous readback. It excludes layout, scene recording and cold
pipeline creation. Batch counts describe scene runs, not hardware draw calls.

On a local macOS run with 300 frames per case, 96 smooth fills shared one
shader batch plus the background quad batch. The zero case used only the
native quad batch. Observed milliseconds per frame are illustrative.

| Renderer | Native | Painted | Zero | 0.6 | 1.0 | Dashes | Custom |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Metal | 0.061 | 0.041 | 0.042 | 0.065 | 0.054 | 0.080 | 0.187 |
| wgpu on macOS | 0.093 | 0.060 | 0.051 | 0.080 | 0.063 | 0.942 | 0.346 |

The shader crate's `continuous_corner_readback_matches_squircle` test checks
every partially covered pixel and samples the interior and exterior. White
on black gives an estimated signed distance of 0.5 minus normalized intensity
in the antialiasing ramp. Compare it with the nearest CPU path point at
1×, 1.25×, 1.5×, 2× and 3×, allowing 0.25 device pixels. The lab's
`corner_checks` tests separately compare shadow alpha to a 2× supersampled
Gaussian reference at selected probes (absolute tolerance 0.08), exercise
clipping and opacity, and check wide-SDR coverage on Metal.

## Editor

The left panel edits the selected type; background, border, and path previews
update together. Each type keeps its own settings for the current session.

- Select a color swatch to edit a stop. Drag its position slider to move it;
  stops stay sorted and the selected stop follows when it crosses another stop.
- **Add** inserts a stop in the largest gap, interpolating its color. **Duplicate**
  makes a coincident stop for a hard edge. **Remove** keeps at least two stops;
  the maximum is 32.
- RGB sliders use 0–255 readouts; alpha uses percent. The hexadecimal color
  readout reflects the selected stop. Small −/+ buttons allow precise steps.
- Linear exposes angle; radial exposes center X/Y and radius X/Y; conic exposes
  angle and center; diamond exposes angle, center, and radius.
- Centers use 0–1 coordinates in the paint bounds. Radius sliders span 0.01–2
  times the full width/height; 0.5 reaches the corresponding edge midpoint.
- Mesh exposes nine control-point RGB colors and X/Y positions. Mesh colors are
  opaque, and its control points replace the stop/angle/center/radius model.
- Editing pauses animation at the currently displayed geometry. **Reset** restores
  only the selected type. Settings are in memory and reset when the app closes.

The editor and previews scroll independently on smaller windows. Headless runs
continue to use deterministic presets and validate rendering independently of
interactive editor state.

```sh
just labs paint                                      # List tasks
just paint -- --help                                 # App options
just paint                                           # Open radial paint examples
just paint linear                                    # Multi-stop linear gradient
just paint conic                                     # Conic gradient
just paint diamond                                   # Diamond gradient
just paint mesh                                      # Hermite mesh gradient
just paint test                                      # Tests (Clippy: just clippy ours)
just paint metal-test                                # Metal API validation
just paint capture                                   # /tmp/paint-lab.png
just paint headless --effect conic --frames 120      # Checks plus CPU wall/readback timing
just labs --profile dev paint headless --frames 120  # Debug build
```

Every command runs from the repository root, so paths resolve from there.

Editor model tests cover sorted stop edits, selection, stop limits and freezing
animation without a geometry jump. The headless checks also verify all analytic gradient geometries at known sample
positions in non-square bounds, stop clamping, hard stops, premultiplied color
interpolation with transparent stops, snapshot/resize behavior and pipeline reuse.
They compare every pixel of native and custom-painted dashed,
asymmetric rounded borders and curved path fills/strokes (tolerance 3/255), and
check transparent source alpha times inherited opacity, clipping without field
remapping, scene replay, resize, runtime serialization rejection, and producer
sharing. Equal-size examples generate one source texture and compile one shared
producer pipeline set. Reported timing includes GPU wait/readback; it is not GPU-only
time or FPS. Coverage is cached separately from the producer with a 64 MiB cap.

## Application API

```rust
use xgpui_shader::{painted, MeshGradient, WindowPaintExt};

let mesh = Arc::new(MeshGradient::new(grid, 18)?);
painted().rounded_lg().bg_paint(mesh.clone());
painted().border_8().border_paint(mesh.clone());
window.paint_path_with_paint(path, mesh.clone());
```

`painted()` is an explicit extension container. Materials are set when building
the element; native hover/theme refinements do not carry custom materials.

Existing `.bg(color)` and `.border_color(color)` methods and Background's GPU
layout remain unchanged. Paint values containing producers are runtime-only and
fail serialization explicitly. See the [integration contract](https://xgpui.dev/extension-paints.html)
for architecture, compatibility impact, coordinate semantics and remaining work.

## Portable headless backend

With the opt-in `wgpu` feature, `just wgpu-test` runs the same coverage and gradient
reference checks through wgpu. `just wgpu-headless --effect mesh --frames 60`
renders the portable mesh; add `--png /tmp/wgpu-mesh.png` for a capture.
`WGPU_BACKEND=vulkan` or `dx12` forces a platform backend; on this Mac the local
portable tests use wgpu/Metal. Interactive windows use native Metal on macOS and D3D11 on Windows.
See [portable paint status](https://xgpui.dev/portable-paints.html)
for validation limits. The [native Windows D3D11 adapter](https://xgpui.dev/native-dx11-paints.html)
uses the same app API; native headless checks use WARP on Windows.

## Experimental user-authored WGSL

`just portable-test` exercises one user shader through native Metal and wgpu.
`just portable-headless --frames 2 --png /tmp/portable-metal.png` and
`just portable-wgpu --frames 2 --png /tmp/portable-wgpu.png` render the same shader
into the three paint sites. The app authoring example in `src/portable.rs` contains
no OS/backend branches or binding declarations. The interactive editor continues
to edit built-in gradients; the user WGSL experiment is headless only.
See [the experimental shader-paint contract](https://xgpui.dev/portable-wgsl-v1.html).

## Pastel waves (moved)

The standalone `--pastel-waves` composition has moved to the
[xgpui-luma lab](https://github.com/gpui-luma-dev/xgpui-luma/blob/main/apps/xgpui-lab/docs/pastel-waves.md), which carries its native Metal, D3D11 and wgpu
producers, the portable WGSL renderer, the path reference and the visual
reference attribution. The last XGPUI copy is at commit `e0a7833`
([source](https://github.com/gpui-luma-dev/xgpui/tree/e0a7833b6e6ae234eb6c19d2988c085e9524daeb/apps/xgpui-ext-lab/paint-lab/src)).
