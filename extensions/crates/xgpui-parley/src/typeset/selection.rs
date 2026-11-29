use super::{Breaks, Piece, Prepared, range_rects};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, CursorStyle, DispatchPhase, FocusHandle,
    GlobalElementId, Hitbox, HitboxBehavior, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window, fill, point, px,
};
use std::{any::TypeId, cell::Cell, ops::Range, rc::Rc, sync::Arc};

gpui::actions!(typeset, [CopySelection]);
const CONTEXT: &str = "SelectableTypeset";

struct CopyBinding;
impl gpui::Global for CopyBinding {}

pub(super) fn bind_copy(cx: &mut App) {
    if cx.has_global::<CopyBinding>() {
        return;
    }
    cx.set_global(CopyBinding);
    let shortcut = if cx.platform_info().is_mac() {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    cx.bind_keys([KeyBinding::new(shortcut, CopySelection, Some(CONTEXT))]);
}

#[derive(PartialEq)]
pub(super) struct TypesetSource {
    source: SharedString,
    pieces: Arc<[Piece]>,
    visible_end: usize,
    breaks: Breaks,
}

struct State<K> {
    key: K,
    focus: FocusHandle,
    anchor: Cell<usize>,
    head: Cell<usize>,
    dragging: Cell<bool>,
}

impl<K> State<K> {
    fn range(&self) -> Range<usize> {
        let (a, b) = (self.anchor.get(), self.head.get());
        a.min(b)..a.max(b)
    }
}

impl TypesetSource {
    fn copied_text(&self, range: Range<usize>) -> String {
        let mut text = String::new();
        for piece in self.pieces.iter().filter(|piece| piece.copied) {
            let start = range.start.max(piece.shown.start);
            let end = range.end.min(piece.shown.end);
            if start < end {
                let source = |index| {
                    self.breaks
                        .to_source(piece.source + (index - piece.shown.start))
                };
                text.push_str(&self.source[source(start)..source(end)]);
            }
        }
        text
    }
}

pub(super) struct Selection<K = TypesetSource> {
    state: Rc<State<K>>,
    hitbox: Hitbox,
}

impl Selection {
    pub(super) fn prepaint(
        id: &GlobalElementId,
        source: &SharedString,
        prepared: &Prepared,
        breaks: &Breaks,
        mut bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        if let Some(height) = prepared.clamp_height {
            bounds.size.height = bounds.size.height.min(height);
        }
        let key = TypesetSource {
            source: source.clone(),
            pieces: prepared.pieces.clone(),
            visible_end: prepared.visible_end(),
            breaks: breaks.clone(),
        };
        Self::track(id, key, bounds, window, cx)
    }

    pub(super) fn paint(&self, prepared: &Prepared, window: &mut Window) {
        let origin = self.hitbox.origin + point(prepared.offset, px(0.));
        let bounds = self.hitbox.bounds;
        let layout = prepared.layout.clone();
        let visible_end = self.state.key.visible_end;
        let index_at = move |position: gpui::Point<Pixels>| {
            if position.y < bounds.top() {
                return Some(0);
            }
            if position.y >= bounds.bottom() {
                return Some(visible_end);
            }
            layout
                .hit_test(position - origin)
                .ok()
                .map(|p| p.byte_index.min(visible_end))
        };
        self.interact(
            window,
            |range| {
                range_rects(&prepared.layout, range)
                    .into_iter()
                    .map(|rect| Bounds::new(origin + rect.origin, rect.size))
                    .collect()
            },
            index_at,
            TypesetSource::copied_text,
        );
    }
}

impl<K: PartialEq + 'static> Selection<K> {
    pub(super) fn track(
        id: &GlobalElementId,
        key: K,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let state = window.with_element_state(id, |previous: Option<Rc<State<K>>>, window| {
            let state = previous
                .filter(|state| state.key == key)
                .unwrap_or_else(|| {
                    Rc::new(State {
                        key,
                        focus: cx.focus_handle(),
                        anchor: Cell::default(),
                        head: Cell::default(),
                        dragging: Cell::default(),
                    })
                });
            window.set_focus_handle(&state.focus, cx);
            (state.clone(), state)
        });
        Self {
            state,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
        }
    }

    pub(super) fn interact(
        &self,
        window: &mut Window,
        rects: impl FnOnce(Range<usize>) -> Vec<Bounds<Pixels>>,
        index_at: impl Fn(Point<Pixels>) -> Option<usize> + Clone + 'static,
        copy_text: impl Fn(&K, Range<usize>) -> String + 'static,
    ) {
        let bounds = self.hitbox.bounds;
        let state = &self.state;
        if state.focus.is_focused(window) && !state.range().is_empty() {
            let mut color = gpui::colors::Colors::for_appearance(window).selected;
            color.a = 0.5;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for rect in rects(state.range()) {
                    window.paint_quad(fill(rect, color));
                }
            });
        }
        window.set_cursor_style(CursorStyle::IBeam, &self.hitbox);
        window.set_key_context(CONTEXT.try_into().expect("valid key context"));
        let hitbox = self.hitbox.clone();
        let down = state.clone();
        let down_index = index_at.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox.is_hovered(window)
                && let Some(index) = down_index(event.position)
            {
                down.anchor.set(index);
                down.head.set(index);
                down.dragging.set(true);
                window.focus(&down.focus, cx);
                window.prevent_default();
                cx.stop_propagation();
                window.refresh();
            }
        });
        let moving = state.clone();
        let move_index = index_at.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            if phase == DispatchPhase::Capture && moving.dragging.get() {
                if event.pressed_button != Some(MouseButton::Left) {
                    moving.dragging.set(false);
                } else if let Some(index) = move_index(event.position)
                    && moving.head.replace(index) != index
                {
                    window.refresh();
                }
            }
        });
        let up = state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, _| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && up.dragging.replace(false)
                && let Some(index) = index_at(event.position)
            {
                up.head.set(index);
                window.refresh();
            }
        });
        let copy = state.clone();
        window.on_action(TypeId::of::<CopySelection>(), move |_, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                let text = copy_text(&copy.key, copy.range());
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        });
    }
}
