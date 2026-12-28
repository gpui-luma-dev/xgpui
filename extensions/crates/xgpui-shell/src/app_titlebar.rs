use super::ShellOptions;
use gpui::{prelude::*, *};

pub(super) fn configure_for_platform(options: &mut WindowOptions, os: OperatingSystem) {
    if os == OperatingSystem::Linux {
        options
            .window_decorations
            .get_or_insert(WindowDecorations::Client);
    } else if matches!(os, OperatingSystem::Mac | OperatingSystem::Windows) {
        let titlebar = options
            .titlebar
            .get_or_insert_with(TitlebarOptions::default);
        titlebar.appears_transparent = true;
        if os == OperatingSystem::Mac {
            titlebar.traffic_light_position = Some(point(px(9.), px(12.)));
            options.app_owns_titlebar_drag = true;
        }
    }
}

/// An explicit drag surface inside an app-composed title bar.
/// Place title text or empty space here; keep buttons/inputs as siblings so their
/// events never initiate a window move. Fill available space with a styled child.
/// Double click honors native macOS behavior or resolved desktop title-bar actions.
#[derive(IntoElement)]
pub struct ShellDragRegion {
    id: ElementId,
    content: AnyElement,
    options: ShellOptions,
}
impl ShellDragRegion {
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            options: ShellOptions::default(),
        }
    }
    /// Match the surrounding window's title-bar action overrides, if any.
    pub fn options(mut self, options: ShellOptions) -> Self {
        self.options = options;
        self
    }
}
struct DragState(Option<Point<Pixels>>);
impl DragState {
    fn starts_move(&mut self, event: &MouseMoveEvent) -> bool {
        if !event.dragging() {
            self.0 = None;
            return false;
        }
        let Some(origin) = self.0 else { return false };
        let delta = event.position - origin;
        if delta.x.abs() < px(4.) && delta.y.abs() < px(4.) {
            return false;
        }
        self.0 = None;
        true
    }
}

impl RenderOnce for ShellDragRegion {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let actions = self.options.resolved_preferences(&cx.desktop_preferences());
        let mac = cx.platform_info().os == OperatingSystem::Mac;
        let native_double_click = mac && self.options.double_click_action.is_none();
        let windows = cx.platform_info().os == OperatingSystem::Windows;
        div()
            .id(self.id)
            .flex_1()
            .min_w_0()
            .h_full()
            .when(windows, |s| s.window_control_area(WindowControlArea::Drag))
            .when(!windows, |s| {
                bind_drag_region(s, &actions, native_double_click, window, cx)
            })
            .child(self.content)
    }
}

pub(super) fn bind_drag_region(
    region: Stateful<Div>,
    actions: &super::ResolvedShellPreferences,
    native_double_click: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let state = window.use_state(cx, |_, _| DragState(None));
    let double_click = actions.double_click_action;
    let middle_click = actions.middle_click_action;
    let right_click = actions.right_click_action;
    let region = region
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(&state, move |state, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count == 2 {
                    state.0 = None;
                    if native_double_click {
                        window.titlebar_double_click();
                    } else {
                        double_click.perform_at(window, event.position);
                    }
                } else {
                    state.0 = Some(event.position);
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(&state, |state, _, _, _| state.0 = None),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            window.listener_for(&state, |state, _, _, _| state.0 = None),
        )
        .on_mouse_down_out(window.listener_for(&state, |state, _, _, _| state.0 = None))
        .on_mouse_down(MouseButton::Middle, move |event, window, cx| {
            cx.stop_propagation();
            middle_click.perform_at(window, event.position);
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            right_click.perform_at(window, event.position);
        });
    // A fast drag can leave the title bar before the first motion event.
    // Only a press inside this region arms the window-wide listener.
    let motion = canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture()
                    && state.read(cx).0.is_some()
                    && state.update(cx, |state, _| state.starts_move(event))
                {
                    window.start_window_move();
                }
            });
        },
    )
    .absolute()
    .size_full();
    region.child(motion)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn titlebar_motion_needs_a_press_and_only_starts_one_move() {
        let origin = point(px(80.), px(20.));
        for delta in [point(px(4.), px(0.)), point(px(0.), px(50.))] {
            let mut state = DragState(Some(origin));
            let mut event = MouseMoveEvent {
                position: origin + point(px(3.), px(1.)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            };
            assert!(!state.starts_move(&event));
            event.position = origin + delta;
            assert!(state.starts_move(&event));
            assert!(!state.starts_move(&event));
        }
    }

    #[::core::prelude::v1::test]
    fn mac_composition_keeps_native_controls_and_title_while_claiming_drag() {
        let mut options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("App title".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        configure_for_platform(&mut options, OperatingSystem::Mac);
        let titlebar = options.titlebar.unwrap();
        assert_eq!(titlebar.title.as_deref(), Some("App title"));
        assert!(titlebar.appears_transparent);
        assert!(titlebar.traffic_light_position.is_some());
        assert!(options.app_owns_titlebar_drag);
    }
    #[::core::prelude::v1::test]
    fn linux_app_titlebar_defaults_to_client_and_preserves_explicit_requests() {
        use WindowDecorations::{Client, Server};

        for (request, expected) in [
            (None, Client),
            (Some(Client), Client),
            (Some(Server), Server),
        ] {
            let mut options = WindowOptions {
                window_decorations: request,
                ..Default::default()
            };
            configure_for_platform(&mut options, OperatingSystem::Linux);
            assert_eq!(options.window_decorations, Some(expected));
            assert!(!options.titlebar.unwrap().appears_transparent);
        }
    }

    #[::core::prelude::v1::test]
    fn windows_requests_custom_chrome() {
        let mut windows = WindowOptions::default();
        configure_for_platform(&mut windows, OperatingSystem::Windows);
        assert!(windows.titlebar.unwrap().appears_transparent);
        assert!(!windows.app_owns_titlebar_drag);
    }
}
