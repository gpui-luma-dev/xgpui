# xgpui-parley

Text extension for **xgpui** using Parley and HarfRust. It provides
text shaping, resolved-face metrics, grayscale rasterization and opt-in BiDi
paragraph layout. GPUI retains native input, frame caches and glyph atlas ownership.

## Dependencies

```toml
[dependencies]
gpui = { package = "xgpui", version = "8.0.0" }
xgpui-parley = "0.13.1"
```

Some functions take `parley` types. Name them through the re-export,
`xgpui_parley::parley`, instead of adding a `parley` dependency of your own,
which could resolve to a different version.

## Select the backend

Register the application's fonts in `font_context`, then construct the backend
before GPUI builds its text caches:

```rust,ignore
use gpui::Application;
use std::sync::Arc;
use xgpui_parley::ParleyTextSystem;

let backend = Arc::new(ParleyTextSystem::new(font_context, "IBM Plex Sans")?);
let app = Application::with_platform_and_text_system(
    gpui_platform::current_platform(false), backend,
);
```

The example also uses `gpui_platform` from the `xgpui-platform` package at `6.0.0`.
The default family must be present; `.SystemUIFont` maps to that family.
`FontFallbacks` specifies ordered fallback. Optional `system-fonts` discovery is
off by default, and native platform initialization remains unchanged.

## Variable fonts

Use typed axis tags with core's precise variation settings:

```rust,ignore
use gpui::{FontTag, FontVariations};

let mut face = gpui::font("Roboto Flex");
face.variations = FontVariations::new([
    (FontTag::WEIGHT, 650.0),
    (FontTag::WIDTH, 85.0),
    (FontTag::SLANT, -7.5),
    (FontTag::OPTICAL_SIZE, 14.0),
])?;
```

`FontTag::ITALIC` selects the registered italic-design axis; custom tags can be
parsed explicitly. Both paragraph and flat-line paths retain effective axes for
metrics and rasterization. GPUI's `font_axes`, `opentype_features` and
`font_capabilities` expose resolved-face inspection. Keep one `VariationPreview`
per inspector and pass precise author settings to `font(&author)` during a drag.
It snaps before resolution and marks the returned font for preview caching.
If the controller runs out of combinations, keep displaying the last admitted
font. On release, commit the original author settings to the document font.
For precise intermediate rendering, mark a clone with `into_preview()`.
The marker is runtime-only. Serialization preserves the coordinates in the
value being saved. See the [slider example](https://xgpui.dev/font-controls.html#interactive-preview-policy).

### Measuring variation previews

Run the headless CPU sweep from the repository root:

```sh
cargo test --locked --config .cargo/validation.toml --release -p xgpui-parley --lib multi_axis_sweep_baseline -- --ignored --nocapture
```

Each case starts with a fresh Parley backend and the bundled Roboto Flex font.
It visits 256 weight, width and slant combinations three times, using either
precise coordinates or the preview controller. The matrix covers a short Latin
specimen and a multilingual paragraph shaped as one line, sizes 14/28/48 px,
scale factors 1/2, and either integer origins or all four horizontal subpixel
placements. The four-placement case deliberately exercises every mask variant
for each glyph in a single update.

Each output row covers one cycle. CPU p50/p95/p99 measure one descriptor
selection, line shape, raster-key lookup and generation of any new masks.
The harness remembers keys and discards the generated pixels. Mask bytes
therefore measure cumulative raster output. Window layout, presentation,
GPUI cache allocations and GPU memory require separate measurements.

For the 48 px paragraph at 2× with all four placements, one Windows release
run (Ryzen 7 255, rustc 1.100.0) measured:

| Coordinates | Backend descriptors | Registered faces | Raster keys | Generated mask bytes | First-cycle CPU p95 | Third-cycle CPU p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Precise | 257 | 515 | 93,184 | 291,909,171 | 8.29 ms | 0.16 ms |
| Quantized | 28 | 57 | 9,828 | 32,283,676 | 7.30 ms | 0.17 ms |

Counts include setup entries. All 48 cases repeated their first-cycle counts
on cycles two and three. These historical CPU measurements predate reclamation.
The draw matrix below measures resident caches and Metal pages.

#### GPUI draw and cache measurements

The companion `preview_frame_cache_matrix` diagnostic runs the same 48 cases
through a GPUI headless window. Each update draws a fresh scene, shapes a line,
exercises the line-wrapper pool and paints glyphs through the window's atlas.
The fixture precomputes descriptors before timing. Draw percentiles include
CPU layout, painting and atlas insertion through arena cleanup. Presentation,
GPU execution and display latency are outside that interval.

```sh
cargo test --release --locked --config .cargo/validation.toml -p xgpui-parley --lib preview_frame_cache_matrix -- --ignored --nocapture
cargo test --release --locked --config .cargo/validation.toml -p xgpui-apple --features test-support,font-kit,runtime_shaders --lib metal_renderer::preview_frame_cache_matrix -- --exact --ignored --nocapture
```

The first command uses Parley with the headless CPU atlas. Its backend counts
now include ordinary selections, ordinary faces, resident preview faces, stable preview IDs and distinct preview font sources. The second uses CoreText and
a real Metal atlas on Apple hardware. It reports the same first four counts and the number of distinct source texts retained for context-dependent fallback,
then pages, allocated bytes and live tiles for the monochrome and polychrome
textures separately. This grayscale workload exercises the monochrome pages.
The **Text layout** workflow also accepts a manual `metal_preview` run.

On Windows (Ryzen 7 255, release), the largest workload produced the following
counts after each of three cycles. Each font/size key held one pooled wrapper.

| Coordinates | Core descriptors | Metrics | Raster bounds | Wrapper keys | First-cycle draw p95 | Third-cycle draw p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Precise | 256 | 256 | 93,184 | 256 | 8.99 ms | 0.35 ms |
| Quantized | 27 | 27 | 9,828 | 27 | 8.02 ms | 0.22 ms |

On the macOS 15 Metal runner, the same paragraph produced the following
native allocations and CPU draw times. Every measured page in this workload
was monochrome. All 48 cases held their first-cycle counts through cycles
two and three. [Native run and full measurement artifact](https://github.com/gpui-luma-dev/xgpui/actions/runs/46417890977)

| Coordinates | Native fonts | Live tiles | Active pages | Allocated texture bytes | First-cycle draw p95 | Third-cycle draw p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Precise | 513 | 93,184 | 409 | 428,867,584 | 55.80 ms | 2.23 ms |
| Quantized | 55 | 9,828 | 45 | 47,185,920 | 46.10 ms | 2.80 ms |

GPUI limits marked previews across controllers in a text system to 32 preview
descriptors, 32 metric entries, 32 wrapper keys, 32 idle wrappers and 12,288
raster-bounds entries on Parley and Apple font-kit / CoreText. The quantized cases
used at most 27 of each descriptor/metric/wrapper resource and 9,828 raster
bounds. Each of these backends keeps up to 64 resident preview faces. Both measured
backends registered at most 55 faces in quantized cases, including setup.
The frame diagnostic checks those limits after each cycle. On Windows the
largest precise sweep held at 32 descriptors, 32 metrics, 32 wrapper keys,
32 idle wrappers, 12,288 raster bounds and 64 resident Parley faces. The
tables above report measurements before eviction.

The same precise 48 px paragraph on macOS reached those five core limits
and 64 resident CoreText faces. Both backends kept 512 stable preview IDs.
Third-cycle CPU draw p95 rose from 0.35 to 2.16 ms on Windows and from
2.23 to 36.06 ms on the macOS runner. With quantization the corresponding
p95 values after reclamation were 0.28 and 1.43 ms. The Metal atlas still
allocated 409 MiB for the precise case and 45 MiB for the quantized case.
All 48 native workloads used single-character replay for shaped IDs.
[Native regression and 144 cycle measurements](https://github.com/gpui-luma-dev/xgpui/actions/runs/46428381728).

Parley and CoreText assign stable IDs to preview fonts. On a cache miss, the
Parley backend restores the original font data and effective coordinates.
CoreText replays the original font selection. For a shaped face, it first
verifies that shaping a single character selects the same native descriptor
and variation coordinates. If selection depends on surrounding text, it keeps
the original text, font IDs, size and run position. Those records share text
across sweeps. A retained line can therefore draw after eviction. Ordinary document fonts
and committed author coordinates have their own lifetime. Each distinct
preview ID keeps a lookup record for the lifetime of the text system. The
diagnostic reports these records separately from resident faces.

Metal budgets **56 MiB of resident preview texture storage per window atlas**,
shared by all preview controllers and both texture kinds.
The largest quantized case used 45 MiB. The extra 11 MiB allows about 24%
headroom for packing and variation in glyph coverage. Measure the change in
whole-page allocation above an equivalent scene with previews disabled. Pages
awaiting GPU completion count toward the budget. For a new page shape, Metal
reports its actual allocation after creation, so a temporary allocation peak
can exceed the resident limit.

Metal stores preview glyphs in dedicated monochrome and color pages. Each scene
holds its pages through paint replay. Metal also holds them through command
completion and skips uploads to pages with pending reads. Under pressure the
atlas releases the oldest idle pages. A subsequent paint of an evicted glyph
rasterizes it again from its stable font ID. When the visible preview alone
cannot fit, additional glyphs are deferred. Ordinary glyph and image pages
have their existing lifetime.

All 48 native workloads held their allocated byte counts across three sweeps.
For the 48 px paragraph at scale 2 with all subpixel placements, the precise
preview fell from 409 MiB to 56 MiB. Its third-cycle CPU draw p95 increased
from 36.06 ms to 46.58 ms. The quantized case used 45 MiB in both runs, with
p95 of 1.43 ms before and 1.32 ms after. Separate Metal readbacks verified
both texture kinds through pending commands and identical pixels when a
retained `ShapedLine` repainted after eviction.
[Native Metal regressions and 144 measurements](https://github.com/gpui-luma-dev/xgpui/actions/runs/46435931783).

**Core API review for #139c (approved 2026-11-30).**

- `PlatformAtlas::preview_glyph` passes the preview policy and raster builder from
  window painting to the platform atlas. Its default uses the existing glyph
  cache. Existing backends require no migration.
- `PreviewAtlasTile` reports a resident tile with an optional scene lifetime
  token, the pages whose retirement can unblock a deferred glyph, or a pending
  GPU read that currently prevents an upload into available space. It adds
  no fields to the GPU sprite or tile layouts.

Both additions are source-compatible and have no serialized representation.
An extension cannot transfer page ownership across core scene replay and
native command submission.

**Core API review for #139b (approved 2026-11-30).**

| Approved API | Purpose and ownership |
| --- | --- |
| `FontVariations::into_preview()` | A controller marks coordinates so GPUI and the native backend can apply the shared preview budget. Existing constructors produce ordinary settings. |
| `FontVariations::is_preview()` | Core and backend code read the same marker during descriptor resolution and shaping. |
| `PlatformTextSystem::is_preview_font(id)` | The backend identifies preview-owned requested and shaped IDs when core caches receive an opaque ID. The default returns false. |
| `PlatformTextSystem::preview_descriptor(id)` | The backend recovers the requested descriptor for reverse lookup after core evicts it. The default returns `None`. |

All four additions are source-compatible. Existing callers require no migration.
New backends opting in should implement both trait methods. Marked settings have
distinct runtime equality and hash identity. The existing JSON map and schema
remain valid, and deserialization produces ordinary author coordinates. The
trait methods carry no serialized data. The core must own these entry points
because an extension cannot inspect native shaped IDs inside the core caches.

**Core API review for #139 (approved 2026-11-30).** The `test-support` feature gains
`TextSystem::cache_counts()` and its return type `TextCacheCounts`. The
five public fields count descriptors, metrics, raster bounds, wrapper keys
and pooled wrappers. They let backend tests inspect the private core maps
between draws. The additions are source-compatible and require no migration.
The snapshot has no serialization contract. An extension can drive the
workload but cannot read the underlying maps.

## Lines and paragraphs

| Path | Supported behavior |
| --- | --- |
| Flat line | One size, unwrapped, start-aligned, automatic base direction, UTF-8 indices and baseline-relative positions. Right-to-left and mixed-direction lines paint in visual order with logical cluster indices. |
| `typeset()` | Element over the paragraph path: inherited GPUI text style, direction/language, wrapping, truncation and line clamps. |
| Paragraph | Explicit base direction and paragraph language through GPUI (`layout_paragraph_with_options`) or `prepare_paragraph_with_options`; line height through the extension only; multiple descriptor runs, reflow, content widths, hit testing, carets and selection geometry. |

### Plain GPUI text and right-to-left

Plain GPUI text (`div().child("…")`, `StyledText`) defaults to the flat-line
path. Call `xgpui_parley::install_text_layout` to lay these elements out as
Parley paragraphs, including mixed-direction wrapping, truncation and logical
hit testing. This also installs the engine for `typeset()`. Use
`set_text_layout_direction` for the app-wide base direction or `typeset().rtl()`
for one element.

Use `window.text_system().layout_paragraph(...)` and `gpui::paint_paragraph`
for paragraph integration. Colors, backgrounds, decorations and editing behavior
remain application-controlled. See the
[paragraph contract](https://github.com/gpui-luma-dev/xgpui/blob/main/extensions/crates/xgpui-parley/PARAGRAPH-BIDI.md)
for source positions, affinity, cache ownership and reflow.

The fallible line API reports unsupported input. GPUI's infallible line hook
uses finite `.notdef` fallback geometry and exposes an error-handler hook;
a fallback result should not be mistaken for complete shaping support.

## The `typeset()` element

With `install_text_layout`, wrap an ordinary styled label in
`xgpui_parley::selectable_text("price", gpui::StyledText::new("מחיר 32 €"))`
to enable drag selection and the platform copy shortcut. Give each selectable
label a stable ID. Copy preserves original line endings and logical text order
across bidi runs and soft wraps. A truncated label copies its visible source
slices. Try both cases in `just text provider-selection`.

`typeset("…")` is a text element shaped by this backend. Install the backend
once, then use it wherever GPUI text would go:

```rust,ignore
// Inside Application::run, with the same Arc passed to with_platform_and_text_system:
xgpui_parley::typeset::install(backend.clone(), cx);

div()
    .w(px(150.0))
    .truncate() // inherited: nowrap + end ellipsis, as for GPUI text
    .child(xgpui_parley::typeset("דוח הכנסות report").rtl().with_id("cell"))
```

It inherits the parent's text style: font, size, line height, color,
`white_space`, the three `text_overflow` modes, `line_clamp` and `text_align`
(`Left`/`Right` act as start/end, so they mirror for right-to-left text). It adds
`.direction(..)`/`.rtl()`/`.ltr()` and `.language(..)`. `.with_id(..)` exposes it
to screen readers as a label, as with `gpui::Text`.

With Parley installed, `.alignment(ParagraphAlignment::Justify)` overrides
inherited alignment. The four choices are logical start, center, logical end
and justify. Justification distributes spare width across soft-wrapped lines.
The final line and lines ending at a hard break use logical start. At unbounded
width, justify also uses logical start. A caller that already holds a shape can
use `shape.layout_with_alignment(Some(width), alignment)`, or `None` for
unbounded width. Alignment changes reuse shaping. Existing `ParagraphOptions`
struct literals and `shape.layout(width)` calls remain source-compatible.

- **Sizing:** wrapping text reports Parley's min-content and max-content widths
  to layout, so it can shrink to its longest word in flex layouts (native GPUI
  text reports its single-line width for both).
- **Truncation:** cuts are logical and checked by reshaping, so joined scripts and
  kerning measure correctly and the base direction puts the ellipsis on the
  correct side. Wrapped text with `line_clamp` truncates at the end.
- **Placement:** unbroken lines are positioned by the element (right edge for
  right-to-left start alignment); wrapped lines use Parley's alignment.
- **Caching:** shapes, reflows and fits live in the installed engine (a GPUI
  global), bounded by a least-recently-used policy.
- **Fallback:** without `install`, it renders as plain GPUI text.

- **Mixed styles:** `.with_highlights([(range, HighlightStyle)])` restyles byte
  ranges over the inherited style, and `.with_runs(Vec<TextRun>)` replaces it,
  as on `StyledText`. Runs may change font family, weight, style, features and
  variations (shaped per run), color, background, underline and strikethrough.
  Truncated text maps back to its source runs, so styles follow the kept text and
  the affix takes its neighbor's style. Decorations use GPUI's own placement.
  Weights and styles need real faces. Use `.with_spans(...)?` to override
  font size or content language on sorted, disjoint UTF-8 byte ranges of the
  original text. A span can cross a run boundary. Omitted fields inherit the
  paragraph defaults. Invalid ranges and nonpositive or nonfinite sizes return
  an error. For example, this label enlarges the platform number:

  ```rust
  typeset("Platform 12").with_spans([ParagraphSpan {
      range: 9..11,
      language: None,
      font_size: Some(px(32.)),
  }])?
  ```

  The engine keys shaping by effective span ranges, sizes and languages after
  hard-break normalization. A sized span scales line height by the inherited
  line-height/font-size ratio when the paragraph specifies a line height.
  Reflow, selection and paint use the shaped sizes. Truncation carries the
  adjacent source style onto the ellipsis. For retained shapes use
  `ParleyTextSystem::prepare_paragraph_with_spans`. Try `just text run-styles`
  to compare Persian and Urdu digit forms and select across different sizes.

Call `typeset(text).selectable("report")` with a stable element ID to enable
read-only drag selection and Ctrl+C (Command+C on macOS). The highlight follows
the visible glyphs across wrapped bidirectional lines. Copy follows logical
source order, preserves source line endings, and skips hidden text and inserted
ellipsis characters. The plain-text fallback without an installed engine
remains display-only. Editing belongs to controls using the paragraph API.

### Passive inline icons

`Typeset::with_inline_icons` inserts monochrome SVGs at ordered UTF-8 byte
boundaries in the original text. For example, place a refresh icon before
the word “Sync”:

```rust
let label = typeset("Ready. Sync now")
    .with_inline_icons([InlineIcon::new(7, size(px(20.), px(20.)), svg_bytes)])?
    .selectable("sync-status");
```

The icon occupies its declared width and height as one in-flow box. Its bottom
edge rests on the text baseline by default. Use `.with_baseline(px(15.))` to
place the baseline 15 logical pixels below its top edge. Icons use the adjacent
text color and share the label's hit target. Dragging from any point inside an
icon starts at its insertion boundary. Copy and the accessible label contain
the original text, including original line endings. Put meaningful status
information in that text.

Truncation keeps an icon with its following source character, or with the
preceding character at end of text. Line clamps clip boxes along with text.
Without the Parley engine the label displays its source text. Try both
baseline placements and drag-copy in `just text inline-icons`.

### Passive inline badges

Mark a nonempty UTF-8 byte range in the original string. The range supplies
the label, so edits to text, selection, clipboard output and accessible names
all refer to the same string.

```rust
let label = typeset("Try Public Beta today")
    .with_inline_badges([InlineBadge::new(4..15, rgb(0x365984))])?
    .selectable("release-status");
```

Badges keep their text on one line, share its baseline, and inherit its font,
size, language and foreground. The background has rounded corners and one
nonbreaking space of horizontal padding on either side. Selecting inside a
badge can copy part of its text. A selection across the badge copies the
source range once. Padding and direction-isolation characters are display
details and add no clipboard bytes. Truncation keeps or removes a whole badge.
Ranges must be ordered, disjoint and confined to one logical line. Plain GPUI
fallback displays the original text. Run `just text inline-badges` for the
wide and narrow mixed-direction examples.

### Interactive inline chips

Give an inline badge a stable ID and a GPUI action. The enclosing view can
handle that action with its usual `.on_action(...)` listener.

```rust
gpui::actions!(release, [ShowRelease]);
let chip = InlineBadge::new(4..15, rgb(0x365984)).with_action("release-chip", ShowRelease);
let label = typeset("Try Public Beta today")
    .with_inline_badges([chip])?
    .selectable("release-status");
```

A visible chip is a tab stop with a button role and a name taken from its
source text. Clicking it or pressing Enter or Space while it has focus
dispatches the action. In a selectable paragraph, dragging from the chip
selects text and cancels activation, even when the pointer returns to its
starting point. Truncated or clamped-away chips have no pointer target or
tab stop. Without the Parley engine, the plain-text fallback displays the
label. Run `just text inline-chips` to try it with an activation counter.

## Color emoji

Glyphs the resolved face has color data for are painted as GPUI emoji sprites,
in plain GPUI text and in `typeset()`. Supported formats: COLR v0 layers, COLR v1
paint graphs (solid, linear, radial and sweep fills, transforms, clips and
composite modes) and color bitmap strikes (sbix, as in Apple Color Emoji, and
CBDT, as in Noto Color Emoji). Register the platform emoji font like any other
font; families named "…Emoji…" with color tables become automatic last-resort
fallbacks, so text styles need not list them.

Use `.font_palette(1)` on a styled container to select its second CPAL palette.
The palette index cascades to children and defaults to zero. A font with no
matching palette uses its first one. COLR foreground layers and gradient stops
use the glyph's text-run color, including alpha. Embedded bitmap emoji keep
their own colors. Run `just text color-glyphs` to switch palettes on the same
glyphs in plain text and `typeset()`.

The raster tests sample a concentric radial gradient and a partial sweep from
Google's COLRv1 Static Test Glyphs font. They check interpolated palette colors,
sweep direction and the colors beyond the gradient stops.

## Monochrome bitmap strikes

Embedded EBDT and CBDT coverage masks use the run's text color and opacity.
An exact device-size strike takes precedence over an outline. Between strikes,
glyphs with outlines use them; bitmap-only glyphs scale the selected strike
with nearest-neighbor sampling. Bearings snap to the device pixel grid.
`just text bitmap-strikes` shows Cozette at its native 13 pixels per em and at
two enlarged sizes.

## Current limits

Synthetic styles, LCD rasterization, dilation, arbitrary embedded widgets, vertical layout and
split-style cluster fragments are unsupported.
Raster requests above 4096 pixels per device dimension are rejected.
An empty right-to-left paragraph places its caret
slightly inside the right edge, following Parley's nominal empty-line advance.

Retained face IDs are not recycled, and old layouts remain rasterizable after
font loading. Pin fonts, fallback, variation settings and shaping versions for
deterministic results; host discovery and raster pixels can still differ.
Windows/Linux use the same adapter. On 2026-11-04 the owner confirmed all native
labs, including text, and `just labs test` passed on Windows. Linux runtime and
focused IME/assistive-technology acceptance remain separate checks.

## Guides and examples

- [Text backend setup, supported subset and validation](https://xgpui.dev/parley-text.html)
- [Wasm font-controls demo](https://xgpui.dev/examples/extensions/?demo=font-controls) — the native lab’s sliders and font inspection, running through Parley in Wasm on WebGPU/WebGL2.
- [Text and editing/IME lab](https://github.com/gpui-luma-dev/xgpui/blob/main/apps/xgpui-ext-lab/text-lab/README.md)
- [Bundled test fonts and licenses](https://github.com/gpui-luma-dev/xgpui/blob/main/extensions/crates/xgpui-parley/tests/fonts/README.md)

Run `just text` from the repository root for the native comparison lab.

## GPUI public API changes: additions and compatibility

Use this crate with xgpui's matching framework packages. Its integration depends
on [xgpui's GPUI API changes](https://xgpui.dev/gpui-public-api.html#added-text-backend-and-paragraph-seams).
See the [compatibility guide](https://xgpui.dev/parley-text.html#gpui-public-api-changes-additions-and-compatibility)
for additions, affected public types and migration requirements.

## Project

[Repository](https://github.com/gpui-luma-dev/xgpui) · [Release preparation](https://xgpui.dev/releasing.html) ·
[Website](https://xgpui.dev/). Licensed under Apache-2.0.

This extension uses its own `0.4.0` version, separate from xgpui core `3.0.0`
and the upstream GPUI baseline.
