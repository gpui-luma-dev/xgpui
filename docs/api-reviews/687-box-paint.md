# Box painting for styled elements (#687)

Approved by the maintainer for XGPUI 10.1.0 (#691). These additions are re-exported by GPUI. Concrete
effects, clocks, easing and fluent builders live in xgpui-shader.

## 1. BoxPainter and Painter

- [x] Reviewed `BoxPainter::paint(&self, &PaintedBox, &mut Window, &mut App)`
  and the `Painter` handle (`Native`, `Custom`, conversion from a painter).
  Core needs a type-erased callback to interleave extension drawing with
  native shadows and children. Implementations are Send + Sync + 'static.
  Clones share a callback and compare by allocation identity.
- These types are additive and require no migration. Native can round-trip.
  Serializing a runtime callback returns an error. Rebuild it from application
  data after loading a style.

- [x] Reviewed `BoxPainter::is_border_visible()`. GPUI uses it to inset
  overflow clips by the resolved layout widths when a replacement border
  is present. The default assumes visible paint. Known transparent borders
  can opt out, and `Painter::Native` restores the native color check.
  This default method requires no migration or serialization changes.
  Only core has the resolved style when computing the overflow mask.

## 2. PaintedBox

- [x] Reviewed the borrowed paint context. It carries bounds, clamped corner
  radii, border widths, resolved style, optional element ID and painter index.
  The index distinguishes slots and list positions. Its numeric encoding
  is internal. Reordering a list moves state with the position.
- [x] Reviewed `trace`, `fill_path` and `border_path`. These helpers could live
  in an extension. Keeping them here gives independent authors one geometry
  implementation without a shader dependency.
- The context comes from GPUI at paint time. These additions have no
  persistent representation and require no migration.

## 3. BoxPaint, BoxPaintSlots and style fields

- [x] Reviewed `BoxPaint::{edit,slots,is_some}` and `BoxPaintSlots`. Unset
  slots inherit. Each specified list replaces the inherited list. Empty
  lists clear decorations and Native restores a fill or border. Storage
  uses one optional Arc per style and allocates on first edit.
- [x] Reviewed `Style::box_paint` and `StyleRefinement::box_paint`. GPUI owns
  style refinement and dispatch. An extension alone cannot participate in
  that cascade. Exhaustive struct literals need `box_paint: Default::default()`
  and exhaustive patterns need the field or `..`. Builder users need no changes.
  Missing fields deserialize to defaults. Empty paint overrides are omitted
  from serialized refinements. The schema covers only serializable values.

## 4. Style::paint_with_id

- [x] Reviewed the identity-aware entry point for custom elements. Pass the
  ID supplied to Element::paint while the element is on the window ID stack.
  GPUI needs this information to distinguish an anonymous child from its
  nearest identified ancestor. The existing Style::paint signature remains
  available and supplies no identity. This is additive, with no wire format
  or required migration.
