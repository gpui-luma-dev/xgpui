# #574: custom cursors from images

Status: **approved by the user on 2026-12-12** following review of PR #575.

Core GPUI public API changes, presented individually. All are additive except
(4), which adds a variant to a public enum.

## 1. `CursorImage` and `CursorBitmap` (new)

- Purpose: the picture of an application's own cursor. A `CursorImage` has a
  logical size, a hotspot measured from its top left, and one or more
  `CursorBitmap`s (straight-alpha RGBA8) at different scales.
- Constructors: `CursorBitmap::new(size, rgba)`, `CursorImage::new(size,
  hotspot, bitmap)`, `.with_bitmap(bitmap)`, and `CursorImage::from_svg(svg,
  size, hotspot)`, which draws 1x, 2x and 3x with resvg. Text in the SVG is
  not drawn, because no font database is loaded.
- For backends: `CursorImage::for_scale(scale)` returns a bitmap of exactly
  that scale, resampled from the nearest larger bitmap by area averaging, with
  the hotspot in device pixels. `CursorBitmap::premultiplied_bgra()` returns the
  layout that X11 and Wayland take.
- Validation: an empty bitmap, a wrong byte count, an empty size or a hotspot
  outside the image is an error.
- Source/serialization compatibility: additive; no serialized formats.
- Migration: none.
- Extension alternative: no. Backends need the type to build native cursors,
  so it lives beside `CursorStyle`.
- [x] Approved: `CursorImage`, `CursorBitmap`.

## 2. `CustomCursor` (new)

- Purpose: a small `Copy` handle to a registered cursor. Keeping it a handle
  (a `u32` id) lets `CursorStyle` stay `Copy`, `Eq` and `Hash`.
- `CustomCursor::id()` is public so that backends can key their native cursors
  by it.
- Source/serialization compatibility: additive.
- Migration: none.
- [x] Approved: `CustomCursor`.

## 3. `App::register_cursor(&self, image: CursorImage) -> CustomCursor` (new)

- Purpose: register a cursor once. The platform builds its native cursor at
  this point, so showing it later costs nothing.
- Lifetime: registered cursors last for the life of the app. There is no
  unregister, which matches how an app uses a fixed set of cursors. One could
  be added later without breaking this API.
- [x] Approved: `App::register_cursor`.

## 4. `CursorStyle::Custom(CustomCursor)` (new variant)

- Purpose: show a registered cursor wherever a built-in one is used, for
  example `.cursor(CursorStyle::Custom(cursor))` or
  `Window::set_window_cursor_style`.
- Serialization: the variant is `#[serde(skip)]` and `#[schemars(skip)]`, so
  existing serialized cursor styles and the JSON schema are unchanged.
  Serializing a `Custom` style is an error, because the handle means nothing
  outside this run of the app.
- **Source compatibility: breaking** for code that matches `CursorStyle`
  exhaustively. Such code needs a `CursorStyle::Custom(_)` arm. In-tree
  backends are updated. Downstream, xgpui-luma's `xgpui-lab` cursor gallery
  (`apps/xgpui-lab/src/shell_lab/cursor_gallery.rs`) matches exhaustively and
  needs the arm when it upgrades. Release as a major version.
- Migration: add `CursorStyle::Custom(_) => …` to exhaustive matches.
- [x] Approved: `CursorStyle::Custom`.

## 5. `Platform::register_cursor(&self, cursor, image)` (new trait method, default no-op)

- Purpose: the hook each backend implements. With the default, a platform
  that doesn't implement it shows the arrow for custom cursors.
- Source compatibility: additive for `Platform` implementors, because of the
  default.
- [x] Approved: `Platform::register_cursor`.

## Backends

| Platform | Native cursor | Scale handling |
| --- | --- | --- |
| macOS | `NSCursor` from an `NSImage` holding every bitmap as an `NSBitmapImageRep` | AppKit picks the sharpest representation per display |
| Windows | `CreateIconIndirect` from a 32-bit top-down DIB | Built at the system DPI when registered |
| Linux X11 | Render-extension cursor from an ARGB32 picture | Built at the display's scale factor when registered |
| Linux Wayland | Image on the pointer's cursor surface, in a `wl_shm` buffer | Drawn per output scale when shown, padded to a multiple of the scale; used even when the compositor offers cursor shapes, which can't carry images |
| Web | CSS `image-set()` of PNG data URLs, falling back to `-webkit-image-set()` and then a single 1x URL | The browser picks the bitmap per device pixel ratio |
| iOS | None: the default no-op | — |

## Verification

- Core unit tests:
  - registration, hotspot and bitmap checks;
  - choosing and resampling a bitmap per scale;
  - premultiplication;
  - SVG drawing at three scales.
- Window test: a hovered element with `CursorStyle::Custom` sets the platform
  cursor, and moving off it returns the arrow.
- The full `xgpui` lib suite passes on macOS (492 tests).
- Compiled locally:
  - macOS;
  - Windows (`x86_64-pc-windows-msvc`), cross-checked;
  - web (`wasm32-unknown-unknown`, through the ext-lab web build).
- Not compiled locally: Linux. This Mac has no Linux sysroot, so the Linux
  backends rely on CI.
- Not yet tried in a live window on any platform.
