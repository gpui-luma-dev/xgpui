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

## Freeform rotation and stretch

Run `just paint freeform` or select **Paints / gradients → Freeform rotation
and stretch** in `just labs`. Both panels use the same centers and colors.
The left panel uses `Brush::freeform_interactive` with point 1 stretched 4×
at 30°. Choose a reference for the right panel without restarting playback.

- **wgpu · Exponential** uses the normalized RGB falloff from Luma’s benchmark
  with unit radius and softness, zero background weight and opaque SDR colors.
- **wgpu · Inverse square** matches the brush weighting for visual checks.
  The dedicated pass uses full-precision axes. Small differences can arise
  from the brush’s packed transform and the BGRA8 surface.
- **Circular brush** keeps an untransformed reference and suspends wgpu updates.

Both wgpu modes render the same pose as the brush into a three-slot shared
surface. If interop fails, the right panel reports the error. Click a wgpu
mode to retry or choose the circular reference.

1. Select a numbered point. The swatch and normalized coordinates identify it.
2. Use **×2** or **÷2** to stretch it, then rotate in 15° steps. A stretch
   below 1 favors the perpendicular axis. Other points keep their settings.
3. Choose **Reset all** to restore circular points.
   Rotating a circular point should leave the image unchanged.
4. Switch counts to load a fresh example. Three points use inline data,
   four enter the specialized path, and 16 exercise the maximum.

### Animation and diagnostics

Press **Run** to animate the selected point. Switch between **Both**,
**Rotation** and **Stretch** while running. Click **Selected point** to
animate **All points** at slightly different rates. At 1× speed the first
point rotates 45° per second and completes a stretch cycle in four seconds.
The sweep covers 1/9 to 9 and lands on exactly 1 at each crossing.
Choose a speed from 0.25× to 4×. The circular reference stays fixed.

**Pause** freezes the current field and last timing sample. Manual shape
edits pause playback too. **Reset all** makes every point circular and clears
the brush counters. Click a point count again to reload its initial preset.

FPS and milliseconds per frame measure the average interval between view
updates over roughly half a second. They include scheduling delays and
do not measure GPU pass duration. Program changes count consecutive
interactive brushes whose fill programs differ. Expect zero throughout
a sweep, including neutral crossings. Backend pipeline creation is separate.

The two panels share one view clock. **CPU build** measures construction of
the brush. **CPU submit** covers packing uniforms, encoding and presenting
the separate wgpu pass. These measure different work. **Completion** is the
smoothed wgpu submit-to-observed-completion interval, including any queue
delay. The main-pass brush has no isolated GPU timer. **Shown** counts frames
composited, **skipped** counts frames dropped before display and **busy**
counts unavailable slots. These counters belong to the surface and restart
on resize. The lab retries a busy slot without advancing to a new pose.
Pausing leaves the last surface in place.

### Performance context for [#639](https://github.com/gpui-luma-dev/xgpui/issues/639)

The spike compared the transformed brush with Luma’s dedicated wgpu field
on a Radeon 780M (Linux, Vulkan RADV). The table shows GPU milliseconds
per offscreen pass, median / p95, while moving one point’s transform.
Each configuration used three processes with 120 measured motion frames
apiece after warmup.

| Resolution | Points | Brush | Luma wgpu |
|---|---:|---:|---:|
| 1920×1080 | 3 | 0.581 / 0.582 | 0.336 / 0.337 |
| 1920×1080 | 4 | 0.681 / 0.682 | 0.418 / 0.419 |
| 1920×1080 | 16 | 0.977 / 1.040 | 0.746 / 1.025 |
| 3840×2160 | 3 | 0.805 / 0.895 | 0.705 / 1.021 |
| 3840×2160 | 4 | 0.844 / 0.865 | 0.832 / 0.994 |
| 3840×2160 | 16 | 2.557 / 2.564 | 1.746 / 1.751 |

Luma’s field had lower median pass time in all six cases. It uses
exponential falloff while the brush uses inverse-square weighting.
The timings exclude surface handoff, final composition and presentation,
so they cannot predict window frame rates. CI checks pixels, validation and
program reuse without timing gates.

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

### Verification and cost

Run `just paint corners-bench --frames 300`, then repeat with `--wgpu`.
Each case draws 96 tiles of 72 × 72 px on a 960 × 640 background. Recording
forces a fresh layout and paint, including path construction. Submission
replays the recorded scene after warmup and includes one synchronous
readback amortized across all frames. These are separate measurements.
They exclude decode, initial upload and cold pipeline creation.

The table gives milliseconds per frame on an Apple M4 Max under macOS
27.2.1, using the median of three 300-frame release runs per backend at
1×. The final column counts actual Metal draws and render encoders for
a warm frame, including the background. Both backends produced the same
counts. Timing varies with the host and workload.

| Case | Metal record | Metal submit | wgpu record | wgpu submit | Draws / passes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native | 0.077 | 0.060 | 0.065 | 0.098 | 1 / 1 |
| Painted | 0.071 | 0.053 | 0.072 | 0.072 | 1 / 1 |
| Explicit 0 | 0.072 | 0.055 | 0.073 | 0.060 | 1 / 1 |
| 0.6 | 0.115 | 0.097 | 0.115 | 0.083 | 2 / 1 |
| 1.0 | 0.115 | 0.061 | 0.114 | 0.066 | 2 / 1 |
| Alternating 0.6 and 1.0 | 0.115 | 0.052 | 0.116 | 0.066 | 2 / 1 |
| Linear brush | 0.115 | 0.059 | 0.116 | 0.071 | 2 / 1 |
| Solid border and fill | 0.171 | 0.069 | 0.174 | 0.088 | 2 / 1 |
| Drop and inset shadows | 0.154 | 0.102 | 0.158 | 0.127 | 4 / 1 |
| Native gradient | 0.912 | 0.058 | 0.943 | 0.988 | 97 / 1 |
| Checkerboard | 0.912 | 0.079 | 0.930 | 0.992 | 97 / 1 |
| Dashed border | 2.914 | 0.122 | 2.978 | 0.953 | 98 / 1 |
| Dashed brush border | 2.452 | 0.217 | 2.365 | 0.564 | 6 / 5 |
| Retained media image | 0.761 | 0.187 | 0.743 | 0.343 | 97 / 1 |
| Custom solid producer | 0.773 | 0.184 | 0.755 | 0.355 | 97 / 1 |

The benchmark prints scene batches. To reproduce the separate API counts,
run the release binary under LLDB with `--corners --headless --frames 1`
and repeat with `--wgpu`. Count hits on the Metal device's
`renderCommandEncoderWithDescriptor:` and `drawPrimitives:vertexStart:vertexCount:`
selectors, including the instance-count and base-instance variants. Use the
second `render_scene_to_image` call per case for warm counts. The first
custom readback took 223 draws and 286 encoders to generate the masks and
96 individual producer textures. Replaying the scene reused both. Prefer
a brush for frequently changing gradients and solid borders. Recording
dashes was the largest CPU cost in this grid.

For browser counts, build the gallery and run `just pages-serve`. Open
`/examples/extensions/?demo=corners&probe=1&backend=webgpu`, then repeat
with `backend=webgl`. The probe observes browser draw calls for the same
grid and compares the first and fourth frames. It counts WebGPU render
passes and WebGL2 runs of draws to the same color attachment. WebGL2 has
no explicit render-pass API. Look for **PASS** on both.

At 2× both browser backends matched the table's warm draw counts, including
one 96-instance draw for mixed fills and one 192-instance draw for fills
with borders. Media dropped from 223 draws to 97, from 190 WebGPU passes
to one and from 127 WebGL2 attachment runs to one. The custom case creates
96 new solid producers on each browser frame, so WebGPU also recorded
96 clear-only passes there. These clears issue no draws.

The native CI jobs run `corner` in the shader library and `corner_checks`
in Paint Lab. They verify native batching and pixels on Metal, D3D11 WARP
and Linux wgpu. The grid compares the mixed frame pixel by pixel with
the two uniform references and requires exact native, omitted and zero
parity. A marked image checks translation, stretching, scale changes,
mask invalidation and replay with one upload. CI timings include debug
overhead and are for diagnostics only.

The shader crate's `continuous_corner_readback_matches_squircle` test checks
every partially covered pixel and samples the interior and exterior. White
on black gives an estimated signed distance of 0.5 minus normalized intensity
in the antialiasing ramp. Compare it with the nearest CPU path point at
1×, 1.25×, 1.5×, 2× and 3×, allowing 0.25 device pixels. The lab's
`corner_checks` tests separately compare shadow alpha to a 2× supersampled
Gaussian reference at selected probes (absolute tolerance 0.08), exercise
clipping and opacity, and check wide-SDR coverage on Metal and D3D11.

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
