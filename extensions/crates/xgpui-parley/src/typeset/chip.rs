use super::{InlineBadge, Prepared};
use gpui::{
    Action, AnyElement, App, AvailableSpace, Bounds, ClickEvent, DispatchPhase, ElementId,
    FocusHandle, MouseButton, MouseMoveEvent, Pixels, Point, Window, div, prelude::*, px,
};
use std::{cell::Cell, fmt, ops::Range, rc::Rc, sync::Arc};

#[derive(Clone)]
pub(super) struct ChipAction {
    pub(super) id: ElementId,
    action: Arc<dyn Action + Sync>,
}

impl fmt::Debug for ChipAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ChipAction")
            .field(&self.id)
            .field(&self.action.name())
            .finish()
    }
}

impl ChipAction {
    pub(super) fn new(id: ElementId, action: impl Action + Sync) -> Self {
        Self {
            id,
            action: Arc::new(action),
        }
    }
}

struct ChipState {
    focus: FocusHandle,
    press: Cell<Option<Point<Pixels>>>,
}

#[derive(Clone)]
struct ChipGesture {
    state: Rc<ChipState>,
    layout: Arc<crate::ParagraphLayout>,
    origin: Point<Pixels>,
}

impl ChipGesture {
    fn moved_to(&self, position: Point<Pixels>) {
        let Some(start) = self.state.press.get() else {
            return;
        };
        if start == position {
            return;
        }
        // Match GPUI's two-pixel drag slop, but always yield when movement
        // selects text, even across two very close caret positions.
        let caret = |p| {
            self.layout
                .hit_test(p - self.origin)
                .ok()
                .map(|hit| hit.byte_index)
        };
        if (position - start).magnitude() > 2. || caret(start) != caret(position) {
            self.state.press.set(None);
        }
    }
}

/// A transparent GPUI button occupies the visible painted badge rectangle.
/// The paragraph underneath still owns text selection and clipboard handling.
pub(super) struct ChipTarget {
    button: AnyElement,
    gesture: ChipGesture,
}

impl ChipTarget {
    pub(super) fn prepaint(
        badge: &InlineBadge,
        display_range: &Range<usize>,
        source: &str,
        prepared: &Prepared,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        let chip = badge.chip.as_ref()?;
        let origin = prepared.origin(bounds);
        let rect = prepared.badge_bounds(display_range)?;
        let mut visible = bounds;
        if let Some(height) = prepared.clamp_height {
            visible.size.height = visible.size.height.min(height);
        }
        let target = Bounds::new(origin + rect.origin, rect.size).intersect(&visible);
        if target.size.width <= px(0.) || target.size.height <= px(0.) {
            return None;
        }
        let state = window.with_global_id(chip.id.clone(), |id, window| {
            window.with_element_state(id, |previous: Option<Rc<ChipState>>, _| {
                let state = previous.unwrap_or_else(|| {
                    Rc::new(ChipState {
                        focus: cx.focus_handle().tab_stop(true),
                        press: Cell::new(None),
                    })
                });
                (state.clone(), state)
            })
        });
        let down = state.clone();
        let gesture = ChipGesture {
            state: state.clone(),
            layout: prepared.layout.clone(),
            origin,
        };
        let up = gesture.clone();
        let action = chip.action.clone();
        let foreground = window.text_style().color;
        let mut button = div()
            .id(chip.id.clone())
            .debug_selector(|| chip.id.to_string())
            .w(target.size.width)
            .h(target.size.height)
            .rounded(px(4.))
            .cursor_pointer()
            .track_focus(&state.focus)
            .role(gpui::accesskit::Role::Button)
            .aria_label(source[badge.range.clone()].to_owned())
            .focus_visible(move |style| style.border_1().border_color(foreground))
            .on_mouse_down(MouseButton::Left, move |event, _, _| {
                down.press.set(Some(event.position));
            })
            .on_click(move |event, window, cx| {
                if let ClickEvent::Mouse(mouse) = event {
                    up.moved_to(mouse.up.position);
                    if up.state.press.take().is_none() || mouse.up.button != MouseButton::Left {
                        return;
                    }
                }
                window.focus(&up.state.focus, cx);
                window.dispatch_action(action.boxed_clone(), cx);
                cx.stop_propagation();
            })
            .into_any_element();
        button.prepaint_as_root(
            target.origin,
            target.size.map(AvailableSpace::Definite),
            window,
            cx,
        );
        Some(Self { button, gesture })
    }

    pub(super) fn paint(&mut self, window: &mut Window, cx: &mut App) {
        self.button.paint(window, cx);
        let gesture = self.gesture.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                if event.pressed_button == Some(MouseButton::Left) {
                    gesture.moved_to(event.position);
                } else {
                    gesture.state.press.set(None);
                }
            }
        });
    }
}
