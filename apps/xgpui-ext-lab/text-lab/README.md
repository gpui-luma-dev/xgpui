# Text lab

Native/Parley comparison, virtualized scrolling, and paragraph editing in one app.
GPUI selects text backends per process; comparison mode launches two windows.
All windows start at 1200 logical pixels high.

## Run

From the repository root:

```sh
just text
just text timings
just text scroll
just text scroll --scroll-frames 640 --exit-after-scroll
just text scrolling-table
just text provider-selection
just text composition
just text paragraph
just text alignment
just text run-styles
just text inline-icons
just text inline-badges
just text inline-chips
just text color-glyphs
just text bitmap-strikes
just text paragraph --timings-only
just text test
just clippy ours
```

`ui` uses debug; timing, scroll and paragraph recipes use release. Common flags:
`--backend native|parley|both`, `--iterations 31`, `--raster-scale 1`, `--lines 5000`.
`--timings-only` and `--exit-after-scroll` run comparison backends sequentially.
Paragraph mode selects Parley; explicit native requests return Unsupported.

In the paragraph view, drag across the read-only mixed-script report below
the selection instructions and press Ctrl+C (Command+C on macOS). The
truncation table and two-line clamp below the editor also support selection.
Paste into the editor to inspect which source characters were copied.

## Plain text base direction

```sh
just labs text direction
just labs text direction-window
```

The first command opens the Parley Right-to-Left page. In section 6, switch
between Auto, Auto or RTL, and Fixed RTL to see how digits, punctuation,
and mixed-script labels align. The explicit LTR column provides a reference.
The second command runs the native probe for redraw and alignment in the
same window after a direction change.

## Modes

| Mode | Coverage | Controls |
| --- | --- | --- |
| Compare | Bundled Plex/Inter; ligatures, combining marks, real fallback, weights 100/400/900; shared single-line editor | Selection, clipboard, grapheme deletion, IME, horizontal caret scrolling |
| Scroll | GPUI `uniform_list`; 100–100,000 distinct lines; normal caches/atlas | Run/pause, 18/24px, weights 400/900 |
| Paragraph | Mixed Arabic/Hebrew/Latin, numbers, wrapping, U+2028, NBSP/ZWSP, Persian/Urdu digits; bundled RTL fonts | Click/drag, visual arrows, Shift selection, typing, clipboard, IME, width toggle, base direction (Auto/RTL/LTR), language (none/ar/fa/ur/he); `typeset()` cells (end/start/middle truncation), tooltip and two-line clamp; UI language (en/he/ar/fa/ur) for every label and control, mirroring the panel for right-to-left languages |

The scroll script advances eight rows/frame through 18/400, 24/400, 24/900,
18/400. Reported row counts include virtualizer measurement/overscan. UI mode
performs no corpus pre-shaping; inactive-window throttling is disabled. Restart
for a cold run. The weighted corpus uses Inter-covered characters; synthetic
fallback styles remain unsupported.

Paragraph Enter/paste normalizes line endings to U+2028. Home/End address the
source; Up/Down preserve x. Next sample resets edits. Undo/redo is not implemented.

## Interop

The single-line editor reuses `gpui/examples/input.rs`. Paragraphs use the same
GPUI input bridge with Parley geometry:

```rust,ignore
let layout = window.text_system().layout_paragraph(text, px(24.0), &runs, width)?;
let hit = layout.hit_test(mouse_position - bounds.origin)?;
let fragments = layout.selection_bounds(anchor, hit)?;
// During paint:
window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
gpui::paint_paragraph(layout.as_ref(), bounds.origin, color_at, window)?;
```

IME callbacks translate UTF-16/source UTF-8, including candidate-relative
selections and CRLF folding. Candidate anchors use the requested caret/fragment;
marked underlines use selection fragments. Edits invalidate painted geometry;
keyboard navigation can obtain the current revision through GPUI's cache.
Handled keys stop propagation to prevent duplicate insertion. Active composition
keys remain with the IME. Caret reveal uses GPUI prepaint autoscroll.

## Measurements

`just text scrolling-table` compares flat GPUI text, provider-backed plain
text and `typeset()` in release mode. Each case starts with its own Parley
backend, pinned fonts and GPUI test window. The same 5,000-row corpus feeds
a virtualized table with a label, a wrapping description and a truncated
cell (100, 220 and 160 px). Every draw checks that the expected 24 rows
were built. The table advances eight rows per frame, warms up for five
frames, then reports median and p95 times for 120 CPU draws including
layout, paint and arena cleanup. GPU execution and display pacing are
outside this measurement.

Windows x86-64 release baseline, median of three runs for each percentile:

| Text path (Parley backend) | CPU draw p50 | CPU draw p95 |
| --- | ---: | ---: |
| Flat GPUI text | 1.082 ms | 1.153 ms |
| Provider-backed GPUI text | 1.409 ms | 1.950 ms |
| `typeset()` | 1.302 ms | 1.733 ms |

| Metric | Scope |
| --- | --- |
| Compare first/warm | First source request / median exact layout cache hit; shared backend state |
| Raster first/warm | Direct bounds + mask generation per unique glyph; bypasses GPUI bounds/atlas caches |
| Scroll corpus | Full first/cached CPU passes; retains all measured layouts |
| Scroll UI | Full-view CPU draw and recorded submission-interval p50/p95/max; includes profiler overhead |
| Paragraph | First source at 320px / exact cache-hit median / new-width reflow median |
| RSS | Whole process; excludes separate GPU allocations |

Warm layout requests verify Arc identity. Paragraph reflow uses distinct widths
`180 + i*0.1`px and retained shaping; it includes layout cloning and glyph
conversion. Font resolution is excluded. Diagnostics use a separate window cache;
UI layout caches start empty but backend state remains warm. Edited text does not
update the displayed seed timings.

CPU diagnostics exclude GPU/presentation. Submission intervals cover frames
classified as animating and are not displayed FPS. Raster diagnostics default to
1x grayscale; live rendering uses display scale. System-font discovery is enabled
for IME fallback and can affect first-use cost.

One macOS/aarch64 release run, sequential 640-frame runs, 2x scale, 5,000 rows:

| Backend | First corpus pass | Cached pass | CPU draw p95 | Final scroll RSS |
| --- | ---: | ---: | ---: | ---: |
| Native | 663.45ms | 0.48ms | 5.95ms | 111.1 MiB |
| Parley | 144.59ms | 0.51ms | 3.37ms | 112.9 MiB |

Corpus and UI are separate runs. Native optical-size policy differs from Parley;
this is not a pixel-equivalent comparison or a cross-platform ranking.

The macOS native fix preserves CTFont variations, features and fallback identity
while instantiating `wght`. Native optical-size behavior is unchanged. The
`native_variations` example tests IDs, advances and masks; pinning `opsz=14` there
matches Parley's default-location widths.

## Validation

Automated tests cover cache reuse/invalidation, mixed-script geometry,
selection/clipboard, grapheme deletion, UTF-16 surrogate/combining selections,
marked candidate replacement, prefix preservation, commit/cancel callbacks,
stale geometry and wrapped candidate anchors. These do not open OS candidate UI.

Manual macOS/aarch64 results (2026-10-24):

| Surface | Result |
| --- | --- |
| Single-line, native + Parley | Japanese–Romaji candidate selection, commit/cancel and popup placement: user-confirmed pass |
| Paragraph, Parley | Typing/paste, visual selection/reflow and accent composition/commit: checked |
| Paragraph U.S. accent panel | Placement, candidate selection, commit and Escape cancel: user-confirmed pass; keyboard settings unchanged |

Remaining: paragraph conversion IMEs, focused Windows/Linux IME and accessibility acceptance,
and broader BiDi/UAX #14 conformance. See [adapter limits](../../../extensions/crates/xgpui-parley/README.md).

## Windows and Linux host testing

The shared adapter uses GPUI's Windows/DX11 or Linux/Wayland/X11 host. Native
window, clipboard, input and GPU initialization stay with GPUI. Windows needs
Visual Studio C++ tools and the Windows SDK (`fxc.exe` for release shaders);
Linux needs native build prerequisites and a Vulkan driver/display session.
Windows native labs and `just labs test` passed in user testing on 2026-11-04.
The current Windows x64 source/test cross-check also passes with the installed
LLVM resource compiler. These replace the earlier missing-`llvm-rc` build notice.
Conversion IME and assistive-technology behavior require their dedicated checks.

PowerShell/Linux shell, from the repository root; omit `--offline` on first use:

```sh
cargo test --locked --config .cargo/validation.toml --manifest-path extensions/crates/xgpui-parley/Cargo.toml --target-dir target --features native-test --test construction
cargo test --locked --config .cargo/validation.toml --manifest-path apps/xgpui-ext-lab/Cargo.toml --bin text-lab --target-dir target
cargo run --release --locked --config .cargo/validation.toml --manifest-path apps/xgpui-ext-lab/Cargo.toml --bin text-lab --target-dir target -- --workload paragraph
```

Use `--backend both` for comparison or `--workload scroll --scroll-frames 640
--exit-after-scroll` for sequential profiling. Test Wayland and X11 separately.
Report OS/display server, scale, GPU/driver and terminal output.

Font licenses: repository Plex assets; [Inter and Noto fixtures](../../../extensions/crates/xgpui-parley/tests/fonts/README.md).


The comparison workload also registers pinned Roboto Flex and shows static
`wght`/`wdth`/negative `slnt`/explicit `opsz` samples, a numeric-feature sample,
and the backend's axis ranges and GSUB/GPOS feature tags. Axis samples are
omitted when the backend does not support explicit variations. The comparison now has live sliders at the top of each window for weight,
width, negative slant, and optical size, with matching presets and two specimen
sizes. Each window is controlled independently. See
[font controls and API review](https://xgpui.dev/font-controls-reference.html).

[Font-controls testing](https://xgpui.dev/font-controls-reference.html#testing-font-controls) includes native
Windows fixture tests, visual checks, and headless comparison commands.


## Live axis controls

```sh
just text --backend both
just labs test axes::tests -- --nocapture
```

Drag any slider or focus it and use arrows (Shift for larger steps), Home, or
End. Presets and Default use the same values on native and Parley. The large
specimen, small wrapping specimen, axis values, and measured advance update
live. While dragging, the specimen uses preview steps of `wght=10`, `wdth=1`,
`slnt=0.25`, and `opsz=1` in design units. Releasing applies the exact pointer
coordinate, including when the preview limit has been reached.
The controls expose slider values and increment/decrement/set-value actions to
accessibility clients.

Each inspector admits at most 512 distinct preview combinations for its
lifetime. On exhaustion it holds the last successful preview and explains why;
previously visited settings, including Default, still work. Restart the lab for
a fresh session. This is a descriptor admission limit, not a global CPU/GPU
memory guarantee. Timings-only runs do not construct the live inspector.

`just labs test` runs the lab suite with backtraces enabled. The filtered command
above runs the pointer/keyboard/preset/preview-limit subset against the real
backends.
