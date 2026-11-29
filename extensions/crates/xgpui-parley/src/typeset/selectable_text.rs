use super::selection::{Selection, bind_copy};
use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, StyledText, Window,
};

/// Enable read-only drag selection and the platform copy shortcut on ordinary
/// GPUI styled text. Give each label a stable ID. Uses the installed provider's
/// selection geometry; providers without it and flat text render as usual.
pub fn selectable_text(id: impl Into<ElementId>, text: StyledText) -> impl IntoElement {
    SelectableText {
        id: id.into(),
        text,
    }
}

struct SelectableText {
    id: ElementId,
    text: StyledText,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Option<Selection<String>>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<gpui::accesskit::Role> {
        Some(gpui::accesskit::Role::Label)
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        node.set_value(self.text.layout().text());
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        bind_copy(cx);
        self.text.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(id, inspector, bounds, state, window, cx);
        let layout = self.text.layout();
        layout.selection_for_range(0..0)?;
        Some(Selection::track(id?, layout.text(), bounds, window, cx))
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        selection: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(selection) = selection else {
            self.text
                .paint(id, inspector, bounds, state, &mut (), window, cx);
            return;
        };
        let layout = self.text.layout();
        layout
            .paint_background(window, cx)
            .expect("prepainted text");
        let hit = layout.clone();
        let copy = layout.clone();
        selection.interact(
            window,
            |range| {
                layout
                    .selection_for_range(range)
                    .map_or_else(Vec::new, |s| s.bounds)
            },
            move |point| Some(hit.index_for_position(point).unwrap_or_else(|ix| ix)),
            move |source, range| {
                let Some(selection) = copy.selection_for_range(range) else {
                    return String::new();
                };
                selection
                    .source_ranges
                    .into_iter()
                    .filter_map(|range| source.get(range))
                    .collect()
            },
        );
        layout
            .paint_foreground(window, cx)
            .expect("prepainted text");
    }
}
