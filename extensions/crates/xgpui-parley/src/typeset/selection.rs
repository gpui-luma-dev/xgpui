use super::{Breaks, Piece, Prepared, range_rects};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, CursorStyle, DispatchPhase, FocusHandle,
    GlobalElementId, Hitbox, HitboxBehavior, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Window, fill, point, px,
};
use std::{any::TypeId, cell::Cell, ops::Range, rc::Rc, sync::Arc};

gpui::actions!(typeset, [CopySelection]);
const CONTEXT: &str = "SelectableTypeset";

pub(super) fn bind_copy(cx: &mut App) {
    let shortcut = if cx.platform_info().is_mac() {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    cx.bind_keys([KeyBinding::new(shortcut, CopySelection, Some(CONTEXT))]);
}

struct State {
    source: SharedString,
    pieces: Arc<[Piece]>,
    visible_end: usize,
    focus: FocusHandle,
    anchor: Cell<usize>,
    head: Cell<usize>,
    dragging: Cell<bool>,
}

impl State {
    fn range(&self) -> Range<usize> {
        let (a, b) = (self.anchor.get(), self.head.get());
        a.min(b)..a.max(b)
    }

    fn copied_text(&self, breaks: &Breaks) -> String {
        let range = self.range();
        let mut text = String::new();
        for piece in self.pieces.iter().filter(|piece| piece.copied) {
            let start = range.start.max(piece.shown.start);
            let end = range.end.min(piece.shown.end);
            if start < end {
                let source = |index| breaks.to_source(piece.source + (index - piece.shown.start));
                text.push_str(&self.source[source(start)..source(end)]);
            }
        }
        text
    }
}

pub(super) struct Selection {
    state: Rc<State>,
    hitbox: Hitbox,
}

impl Selection {
    pub(super) fn prepaint(
        id: &GlobalElementId,
        source: &SharedString,
        prepared: &Prepared,
        mut bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let visible_end = if let Some(height) = prepared.clamp_height {
            bounds.size.height = bounds.size.height.min(height);
            prepared
                .layout
                .parley_layout()
                .lines()
                .take_while(|line| px(line.metrics().block_min_coord) < height)
                .last()
                .map_or(0, |line| {
                    let range = line.text_range();
                    // A hard break leading into the first hidden row is outside the selection.
                    let last_line = &prepared.layout.source()[range.clone()];
                    range.start + last_line.trim_end_matches(super::LINE_SEPARATOR).len()
                })
        } else {
            prepared.layout.source().len()
        };
        let state = window.with_element_state(id, |previous: Option<Rc<State>>, window| {
            let state = previous
                .filter(|s| {
                    s.source == *source
                        && s.pieces == prepared.pieces
                        && s.visible_end == visible_end
                })
                .unwrap_or_else(|| {
                    Rc::new(State {
                        source: source.clone(),
                        pieces: prepared.pieces.clone(),
                        visible_end,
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

    pub(super) fn paint(&self, prepared: &Prepared, breaks: &Breaks, window: &mut Window) {
        let origin = self.hitbox.origin + point(prepared.offset, px(0.));
        let bounds = self.hitbox.bounds;
        let state = &self.state;
        if state.focus.is_focused(window) && !state.range().is_empty() {
            let mut color = gpui::colors::Colors::for_appearance(window).selected;
            color.a = 0.5;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for rect in range_rects(&prepared.layout, state.range()) {
                    window.paint_quad(fill(Bounds::new(origin + rect.origin, rect.size), color));
                }
            });
        }
        window.set_cursor_style(CursorStyle::IBeam, &self.hitbox);
        window.set_key_context(CONTEXT.try_into().expect("valid key context"));
        let layout = prepared.layout.clone();
        let visible_end = state.visible_end;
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
        let breaks = breaks.clone();
        window.on_action(TypeId::of::<CopySelection>(), move |_, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                let text = copy.copied_text(&breaks);
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        });
    }
}
