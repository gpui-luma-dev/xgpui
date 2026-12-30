//! Runtime decoration of a resolved style. No renderer-specific dependencies.
use crate::{
    App, Bounds, Corners, Edges, GlobalElementId, Path, PathBuilder, Pixels, Style, Window, point,
    px,
};
use refineable::{IsEmpty, Refineable};
use std::sync::Arc;

/// Draw one part of the box using ordinary window paint commands.
pub trait BoxPainter: Send + Sync + 'static {
    /// Whether a replacement border should inset clipped contents by the layout
    /// border widths. Override for a known transparent border. This does not
    /// suppress the paint callback or affect other slots.
    fn is_border_visible(&self) -> bool {
        true
    }

    /// Called in the element's opacity and ancestor clipping context.
    fn paint(&self, area: &PaintedBox<'_>, window: &mut Window, cx: &mut App);
}

/// Shared runtime painter. Native restores GPUI drawing in a replacement slot.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub enum Painter {
    /// Use the native fill or border. Does nothing in decoration lists.
    #[default]
    Native,
    /// Runtime callbacks cannot be serialized.
    #[serde(skip)]
    Custom(Arc<dyn BoxPainter>),
}
impl<T: BoxPainter> From<T> for Painter {
    fn from(value: T) -> Self {
        Self::Custom(Arc::new(value))
    }
}
impl std::fmt::Debug for Painter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Native => "Native",
            Self::Custom(_) => "Custom",
        })
    }
}
impl PartialEq for Painter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Native, Self::Native) => true,
            (Self::Custom(a), Self::Custom(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// Each specified slot replaces the corresponding inherited slot in full.
#[derive(
    Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct BoxPaintSlots {
    /// Before outer shadows.
    pub behind: Option<Vec<Painter>>,
    /// Between outer and inset shadows.
    pub background: Option<Painter>,
    /// After contents.
    pub border: Option<Painter>,
    /// After the border.
    pub above: Option<Vec<Painter>>,
}

/// One optional shared allocation per styled box, including in refinements.
#[derive(
    Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct BoxPaint(Option<Arc<BoxPaintSlots>>);

impl BoxPaint {
    /// Change only the slots to override. Use an empty vector to clear a list.
    pub fn edit(&mut self) -> &mut BoxPaintSlots {
        Arc::make_mut(self.0.get_or_insert_with(Default::default))
    }
    /// Read the overrides without allocating.
    pub fn slots(&self) -> Option<&BoxPaintSlots> {
        self.0.as_deref()
    }
    /// Whether any slot is specified.
    pub fn is_some(&self) -> bool {
        !self.is_empty()
    }
}
impl IsEmpty for BoxPaint {
    fn is_empty(&self) -> bool {
        self.slots().is_none_or(|s| *s == BoxPaintSlots::default())
    }
}
impl Refineable for BoxPaint {
    type Refinement = Self;
    fn refine(&mut self, refinement: &Self) {
        let Some(r) = refinement.slots() else { return };
        if self.0.is_none() {
            *self = refinement.clone();
            return;
        }
        let s = self.edit();
        if r.behind.is_some() {
            s.behind.clone_from(&r.behind)
        }
        if r.background.is_some() {
            s.background.clone_from(&r.background)
        }
        if r.border.is_some() {
            s.border.clone_from(&r.border)
        }
        if r.above.is_some() {
            s.above.clone_from(&r.above)
        }
    }
    fn refined(mut self, r: Self) -> Self {
        self.refine(&r);
        self
    }
    fn is_superset_of(&self, r: &Self) -> bool {
        r.subtract(self).is_empty()
    }
    fn subtract(&self, r: &Self) -> Self {
        let (Some(s), Some(r)) = (self.slots(), r.slots()) else {
            return self.clone();
        };
        let mut d = Self::default();
        if s.behind != r.behind {
            d.edit().behind = s.behind.clone()
        }
        if s.background != r.background {
            d.edit().background = s.background.clone()
        }
        if s.border != r.border {
            d.edit().border = s.border.clone()
        }
        if s.above != r.above {
            d.edit().above = s.above.clone()
        }
        d
    }
}

/// Geometry and resolved state of the receiving element, in logical pixels.
pub struct PaintedBox<'a> {
    /// Layout bounds, before extending for any glow.
    pub bounds: Bounds<Pixels>,
    /// Resolved and clamped radii.
    pub corner_radii: Corners<Pixels>,
    /// Per-edge widths, independent of native border color.
    pub border_widths: Edges<Pixels>,
    /// Style after interaction refinements.
    pub style: &'a Style,
    /// Identity of the receiving element, absent for anonymous boxes.
    pub element_id: Option<&'a GlobalElementId>,
    /// Stable within the element, distinct across slots and list positions.
    pub painter_index: usize,
}
impl PaintedBox<'_> {
    pub(crate) fn draw(
        &mut self,
        painter: &Painter,
        index: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if let Painter::Custom(p) = painter {
            self.painter_index = index;
            p.paint(self, window, cx);
            true
        } else {
            false
        }
    }
    /// Append a closed contour, offset outwards by grow.
    pub fn trace(&self, grow: Pixels, path: &mut PathBuilder) {
        let b = self.bounds.dilate(grow);
        if b.is_empty() {
            return;
        }
        let r = self
            .corner_radii
            .map(|v| (*v + grow).max(px(0.)))
            .clamp_radii_for_quad_size(b.size);
        contour(path, b, r.map(|v| point(*v, *v)));
    }
    /// A filled rounded rectangle.
    pub fn fill_path(&self) -> Option<Path<Pixels>> {
        if self.bounds.is_empty() {
            return None;
        }
        let mut p = PathBuilder::fill();
        self.trace(px(0.), &mut p);
        p.build().ok()
    }
    /// Even-odd border with independently inset elliptical inner corners.
    pub fn border_path(&self) -> Option<Path<Pixels>> {
        let w = self.border_widths;
        if self.bounds.is_empty() || w == Edges::default() {
            return None;
        }
        let mut p = PathBuilder::fill();
        self.trace(px(0.), &mut p);
        let b = self.bounds.extend(w.map(|v| -*v));
        if b.size.width > px(0.) && b.size.height > px(0.) {
            let r = self.corner_radii;
            let inset = |radius: Pixels, x: Pixels, y: Pixels| {
                point(
                    (radius - x).max(px(0.)).min(b.size.width),
                    (radius - y).max(px(0.)).min(b.size.height),
                )
            };
            contour(
                &mut p,
                b,
                Corners {
                    top_left: inset(r.top_left, w.left, w.top),
                    top_right: inset(r.top_right, w.right, w.top),
                    bottom_right: inset(r.bottom_right, w.right, w.bottom),
                    bottom_left: inset(r.bottom_left, w.left, w.bottom),
                },
            );
        }
        p.build().ok()
    }
}
fn contour(p: &mut PathBuilder, b: Bounds<Pixels>, r: Corners<crate::Point<Pixels>>) {
    if b.size.width <= px(0.) || b.size.height <= px(0.) {
        return;
    }
    let (l, t, x, y) = (b.left(), b.top(), b.right(), b.bottom());
    let (a, c, d, e) = (r.top_left, r.top_right, r.bottom_right, r.bottom_left);
    p.move_to(point(l + a.x, t));
    for (start, radius, end) in [
        (point(x - c.x, t), c, point(x, t + c.y)),
        (point(x, y - d.y), d, point(x - d.x, y)),
        (point(l + e.x, y), e, point(l, y - e.y)),
        (point(l, t + a.y), a, point(l + a.x, t)),
    ] {
        p.line_to(start);
        if radius.x > px(0.) && radius.y > px(0.) {
            p.arc_to(radius, px(0.), false, true, end)
        } else {
            p.line_to(end)
        }
    }
    p.close();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StyleRefinement, TestAppContext, blue, canvas, div, gpui, prelude::*, red, size};
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<usize>>>);
    impl BoxPainter for Recorder {
        fn paint(&self, a: &PaintedBox, _: &mut Window, _: &mut App) {
            assert!(a.element_id.is_some());
            assert_eq!(a.corner_radii.top_left, px(10.));
            assert_eq!(a.border_widths.left, px(2.));
            self.0.lock().unwrap().push(a.painter_index);
        }
    }
    impl Render for Recorder {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = Painter::from(self.clone());
            let mut d = div()
                .id("receiver")
                .w(px(60.))
                .h(px(20.))
                .rounded(px(999.))
                .bg(red())
                .border_2()
                .border_color(blue());
            let s = d.style().box_paint.edit();
            s.behind = Some(vec![p.clone(), p.clone()]);
            s.background = Some(p.clone());
            s.border = Some(p.clone());
            s.above = Some(vec![p]);
            let log = self.0.clone();
            d.child(
                canvas(|_, _, _| (), move |_, _, _, _| log.lock().unwrap().push(99)).size_full(),
            )
        }
    }
    #[gpui::test]
    fn dispatches_around_contents_without_native_duplicates(cx: &mut TestAppContext) {
        let rec = Recorder::default();
        let h = cx.add_window(|_, _| rec.clone());
        cx.update_window(h.into(), |_, w, cx| {
            rec.0.lock().unwrap().clear();
            w.draw(cx).clear(cx);
            assert_eq!(*rec.0.lock().unwrap(), [2, 4, 0, 99, 1, 3]);
            assert!(w.painted_quads().is_empty());
        })
        .unwrap();
    }
    #[gpui::test]
    fn anonymous_containers_dispatch_box_painters(cx: &mut TestAppContext) {
        use crate::{ListAlignment, ListState, container_query, image_cache, list, retain_all};
        #[derive(Clone, Default)]
        struct Probe(Arc<Mutex<Vec<usize>>>);
        impl BoxPainter for Probe {
            fn paint(&self, a: &PaintedBox, w: &mut Window, _: &mut App) {
                assert!(a.element_id.is_none());
                assert_eq!(w.element_opacity(), 0.5);
                self.0.lock().unwrap().push(a.painter_index);
            }
        }
        fn decorated(mut el: impl Styled + IntoElement, p: &Probe) -> impl IntoElement {
            let slots = el.style().box_paint.edit();
            slots.background = Some(p.clone().into());
            slots.border = Some(p.clone().into());
            el.opacity(0.5).size(px(40.))
        }
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let state = ListState::new(1, ListAlignment::Top, px(0.));
                div()
                    .flex()
                    .child(decorated(
                        list(state, |_, _, _| div().h(px(8.)).into_any()),
                        self,
                    ))
                    .child(decorated(container_query(|_, _, _| div()), self))
                    .child(decorated(image_cache(retain_all("cache")), self))
            }
        }
        let probe = Probe::default();
        let h = cx.add_window(|_, _| probe.clone());
        cx.update_window(h.into(), |_, w, cx| {
            probe.0.lock().unwrap().clear();
            w.draw(cx).clear(cx);
            assert_eq!(*probe.0.lock().unwrap(), [0, 1, 0, 1, 0, 1]);
        })
        .unwrap();
    }

    #[test]
    fn list_replacement_clearing_and_native_restoration() {
        let p = Painter::from(Recorder::default());
        let mut base = StyleRefinement::default();
        assert!(
            !serde_json::to_value(&base)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("box_paint")
        );
        assert_eq!(size_of::<BoxPaint>(), size_of::<usize>());
        let slots = base.box_paint.edit();
        slots.background = Some(p.clone());
        slots.border = Some(p.clone());
        slots.above = Some(vec![p.clone(), p.clone()]);
        assert!(serde_json::to_value(&base).is_err());
        let mut change = StyleRefinement::default();
        change.box_paint.edit().above = Some(vec![p.clone()]);
        change.box_paint.edit().border = Some(Painter::Native);
        let merged = base.clone().refined(change.clone());
        assert!(merged.is_superset_of(&change));
        let resolved = Style::default().refined(merged);
        let s = resolved.box_paint.slots().unwrap();
        assert_eq!(s.above.as_ref().unwrap().len(), 1);
        assert_eq!(s.background, Some(p));
        assert_eq!(s.border, Some(Painter::Native));
        assert_eq!(
            base.box_paint
                .slots()
                .unwrap()
                .above
                .as_ref()
                .unwrap()
                .len(),
            2
        );
        change.box_paint.edit().above = Some(vec![]);
        assert_eq!(
            resolved.refined(change).box_paint.slots().unwrap().above,
            Some(vec![])
        );
    }
    #[test]
    fn paths_handle_uneven_edges_and_collapsed_interiors() {
        let style = Style::default();
        let mut a = PaintedBox {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(40.), px(20.))),
            corner_radii: Corners::all(px(8.)),
            border_widths: Edges::default(),
            style: &style,
            element_id: None,
            painter_index: 0,
        };
        assert!(a.border_path().is_none());
        a.border_widths.left = px(3.);
        a.border_widths.top = px(5.);
        assert!(!a.border_path().unwrap().vertices.is_empty());
        a.border_widths = Edges::all(px(20.));
        assert_eq!(
            a.border_path().unwrap().vertices.len(),
            a.fill_path().unwrap().vertices.len()
        );
        a.bounds.size.width = px(0.);
        assert!(a.fill_path().is_none() && a.border_path().is_none());
    }
}
