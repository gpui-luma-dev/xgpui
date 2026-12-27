//! Display only selected backend traces. Never copy the application log or environment.
use super::*;
use futures::{StreamExt, channel::mpsc};
use std::sync::{LazyLock, Mutex};

const SETTINGS: &str = "gpui_linux::settings";
const CONFIGURE: &str = "gpui_linux::configure";
const COMPOSITOR: &str = "gpui_linux::compositor";

fn geometry(bounds: Bounds<Pixels>) -> String {
    format!(
        "{:.2} × {:.2} at {:.2}, {:.2}",
        bounds.size.width.as_f32(),
        bounds.size.height.as_f32(),
        bounds.origin.x.as_f32(),
        bounds.origin.y.as_f32()
    )
}

#[derive(Default)]
struct Trace {
    compositor: String,
    settings: String,
    configures: VecDeque<(u64, String)>,
    listeners: Vec<mpsc::Sender<()>>,
}

impl Trace {
    fn record(&mut self, target: &str, message: String) {
        match target {
            SETTINGS if self.settings != message => self.settings = message,
            COMPOSITOR => self.compositor = message.lines().next().unwrap_or_default().to_owned(),
            CONFIGURE => {
                let Some((id, event)) = message.split_once(' ') else {
                    return;
                };
                let Ok(id) = id.parse() else { return };
                self.configures.push_front((id, event.to_owned()));
                self.configures.truncate(64);
            }
            _ => return,
        }
        // One queued redraw is enough during a burst of configure events.
        self.listeners.retain_mut(|tx| match tx.try_send(()) {
            Ok(()) => true,
            Err(err) => err.is_full(),
        });
    }

    fn history(&self, id: u64) -> Vec<String> {
        self.configures
            .iter()
            .filter(|(window, _)| *window == id)
            .take(10)
            .map(|(_, event)| event.clone())
            .collect()
    }
}

static TRACE: LazyLock<Mutex<Trace>> = LazyLock::new(Default::default);

struct LabLogger(env_logger::Logger);
impl log::Log for LabLogger {
    fn enabled(&self, meta: &log::Metadata<'_>) -> bool {
        matches!(meta.target(), SETTINGS | CONFIGURE | COMPOSITOR) || self.0.enabled(meta)
    }
    fn log(&self, record: &log::Record<'_>) {
        if matches!(record.target(), SETTINGS | CONFIGURE | COMPOSITOR) {
            TRACE
                .lock()
                .unwrap()
                .record(record.target(), record.args().to_string());
        }
        self.0.log(record);
    }
    fn flush(&self) {
        self.0.flush();
    }
}

pub(super) fn init_logger() {
    let logger = env_logger::Builder::from_default_env().build();
    let level = logger.filter().max(log::LevelFilter::Debug);
    log::set_boxed_logger(Box::new(LabLogger(logger))).expect("install Shell Lab logger");
    log::set_max_level(level);
}

struct Panel {
    heading: &'static str,
    lines: Vec<String>,
}

pub(super) struct Report(Vec<Panel>);
impl Report {
    pub(super) fn text(&self) -> String {
        let mut text = String::from("Shell Lab · Linux Diagnostics\n");
        for panel in &self.0 {
            text.push_str(&format!(
                "\n{}\n{}\n",
                panel.heading,
                panel.lines.join("\n")
            ));
        }
        text
    }
}

impl Lab {
    pub(super) fn toggle_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.diagnostics.take().is_none() {
            // Reconnection can change sources without changing resolved values.
            let (tx, mut updates) = mpsc::channel(0);
            let mut trace = TRACE.lock().unwrap();
            trace.listeners.retain(|tx| !tx.is_closed());
            trace.listeners.push(tx);
            drop(trace);
            self.diagnostics = Some(cx.spawn(async move |this, cx| {
                while updates.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    pub(super) fn diagnostic_report(&self, window: &Window, cx: &App) -> Report {
        let id = window.window_handle().window_id().as_u64();
        let (compositor, settings, history) = {
            let trace = TRACE.lock().unwrap();
            (
                trace.compositor.clone(),
                trace.settings.clone(),
                trace.history(id),
            )
        };
        let backend = cx.compositor_name();
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "not reported".into());
        let desktop = cx
            .graphical_environment()
            .and_then(|env| env.desktop_environment())
            .unwrap_or_else(|| "not reported".into());
        let output = window
            .display(cx)
            .map(|display| {
                format!(
                    "Output {} · {}",
                    u64::from(display.id()),
                    geometry(display.bounds())
                )
            })
            .unwrap_or_else(|| "Output pending".into());
        let viewport = window.viewport_size();
        // X11 reports current geometry even in maximized and fullscreen modes.
        let restore_bounds =
            backend == "Wayland" && (window.is_fullscreen() || window.is_maximized());
        let mode = match window.window_decorations() {
            Decorations::Server => "Server",
            Decorations::Client { .. } => "Client",
        };
        let resolved = self
            .overrides
            .shell_options()
            .resolved_preferences_for_app(cx);
        let mut sources = settings.lines();
        let portal = sources.next().unwrap_or("Waiting for first read");
        let state = window_state(window);
        let button_names = |buttons: &[Option<WindowButton>]| {
            let labels = buttons
                .iter()
                .flatten()
                .map(|button| format!("{button:?}"))
                .collect::<Vec<_>>();
            if labels.is_empty() {
                "none".into()
            } else {
                labels.join(", ")
            }
        };
        let buttons = cx
            .button_layout()
            .map(|layout| {
                format!(
                    "Left · {}    Right · {}",
                    button_names(&layout.left),
                    button_names(&layout.right)
                )
            })
            .unwrap_or_else(|| "Button layout · default".into());
        Report(vec![
            Panel {
                heading: "Session",
                lines: vec![
                    format!("Backend · {backend}"),
                    format!(
                        "{} · {}",
                        if backend == "X11" {
                            "Window manager"
                        } else {
                            "Compositor"
                        },
                        if compositor.is_empty() {
                            "not reported"
                        } else {
                            &compositor
                        }
                    ),
                    format!("Desktop · {desktop}"),
                    format!("Session type · {session}"),
                    format!("Settings portal · {portal}"),
                ],
            },
            Panel {
                heading: "Output and scaling",
                lines: vec![
                    output,
                    format!(
                        "Viewport · {:.2} × {:.2} logical px",
                        viewport.width.as_f32(),
                        viewport.height.as_f32()
                    ),
                    format!("Device scale · {:.3}×", window.scale_factor()),
                    format!(
                        "Desktop text scale · {}",
                        detected(cx.desktop_preferences().text_scale)
                    ),
                    format!("Additional text scale · {:.2}×", cx.text_scale_factor()),
                    format!("Shell text scale · {:.2}×", resolved.text_scale),
                ],
            },
            Panel {
                heading: "Window and frame",
                lines: vec![
                    format!("Requested · {:?}    Negotiated · {mode}", self.requested),
                    format!(
                        "{state} · {}",
                        if window.is_window_active() {
                            "Active"
                        } else {
                            "Inactive"
                        }
                    ),
                    format!(
                        "{} · {}",
                        if restore_bounds {
                            "Restore bounds"
                        } else {
                            "Outer bounds"
                        },
                        geometry(window.window_bounds().get_bounds())
                    ),
                    if restore_bounds {
                        "Live size shown under Output and scaling".into()
                    } else {
                        format!(
                            "Inner bounds · {}",
                            geometry(window.inner_window_bounds().get_bounds())
                        )
                    },
                    buttons,
                ],
            },
            Panel {
                heading: "Desktop sources before overrides",
                lines: sources.map(str::to_owned).collect(),
            },
            Panel {
                heading: "Configure events · newest first",
                lines: if history.is_empty() {
                    vec!["Waiting for configure".into()]
                } else {
                    history
                },
            },
            Panel {
                heading: "Window events · newest first",
                lines: self.events.iter().rev().cloned().collect(),
            },
        ])
    }

    pub(super) fn render_diagnostics(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let report = self.diagnostic_report(window, cx);
        let wide = window.viewport_size().width >= px(860.);
        let mode = if self.requested == WindowDecorations::Client {
            WindowDecorations::Server
        } else {
            WindowDecorations::Client
        };
        let copy = self
            .events
            .back()
            .is_some_and(|e| e == "Report copy requested");
        div()
            .id("linux-diagnostics-view")
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x0f172a))
            .text_color(rgb(0xe2e8f0))
            .text_size(px(14.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .when(wide, |s| s.flex_1())
                            .when(!wide, |s| s.w_full())
                            .text_size(px(23.))
                            .font_weight(FontWeight::BOLD)
                            .child("Linux Diagnostics"),
                    )
                    .child(self.button(
                        "back",
                        "Shell Lab",
                        None,
                        true,
                        Action::ToggleDiagnostics,
                        cx,
                    ))
                    .child(self.button(
                        "switch-frame",
                        &format!("Request {mode:?}"),
                        None,
                        true,
                        Action::RequestDecorations(mode),
                        cx,
                    ))
                    .child(self.button(
                        "copy-report",
                        "Copy report",
                        None,
                        true,
                        Action::CopyDiagnostics,
                        cx,
                    )),
            )
            .child(div().text_color(rgb(0x5eead4)).child(if copy {
                if cx.compositor_name() == "Wayland" {
                    "Copy requested. Wayland requires a keyboard or pointer press in the app."
                } else {
                    "Report copy requested"
                }
            } else {
                "Live readings · Resize the window or move it between displays to compare events."
            }))
            .child(
                div()
                    .id("diagnostic-panels")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(report.0.chunks(2).map(|pair| {
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap_3()
                            .when(!wide, |s| s.flex_col())
                            .children(pair.iter().map(|panel| {
                                div()
                                    .id(panel.heading)
                                    .role(Role::Group)
                                    .aria_label(panel.heading)
                                    .aria_description(panel.lines.join("\n"))
                                    .min_w_0()
                                    .when(wide, |s| s.flex_1())
                                    .flex()
                                    .flex_col()
                                    .p_3()
                                    .gap_1()
                                    .bg(rgb(0x18253a))
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(rgb(0x334155))
                                    .child(
                                        div()
                                            .text_color(rgb(0x93c5fd))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .mb_1()
                                            .child(panel.heading),
                                    )
                                    .children(
                                        panel.lines.iter().map(|line| div().child(line.clone())),
                                    )
                            }))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn fractional_geometry_hides_float_noise() {
        let bounds = Bounds::new(
            point(px(242.40001), px(-4.8)),
            size(px(1060.), px(849.60004)),
        );
        assert_eq!(geometry(bounds), "1060.00 × 849.60 at 242.40, -4.80");
    }

    #[test]
    fn trace_scopes_configures_and_excludes_unrelated_logs() {
        let mut trace = Trace::default();
        trace.record(CONFIGURE, "2 other".into());
        trace.record("other", "1 secret".into());
        trace.record(CONFIGURE, "invalid".into());
        assert!(trace.history(1).is_empty());
        for i in 1..=70 {
            trace.record(CONFIGURE, format!("1 Wayland #{i}"));
        }
        assert_eq!(trace.configures.len(), 64);
        assert_eq!(trace.history(1).len(), 10);
        assert_eq!(trace.history(1)[0], "Wayland #70");
    }

    #[gpui::test]
    fn switch_views_and_copy_current_window(cx: &mut TestAppContext) {
        let (handle, lab) = cx.update(|cx| open_lab(cx, WindowDecorations::Client, false).unwrap());
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let before = visual.update(|w, _| w.window_bounds());
        for label in ["Linux Diagnostics", "Copy report", "Shell Lab"] {
            visual.update(|w, app| w.draw(app).clear(app));
            let button = visual.debug_bounds(label).expect(label);
            visual.simulate_click(button.center(), Modifiers::default());
        }
        visual.read(|app| {
            assert!(lab.read(app).diagnostics.is_none());
            let text = app.read_from_clipboard().unwrap().text().unwrap();
            assert!(text.contains("Requested · Client"));
            assert!(text.contains("Settings portal"));
            assert!(text.contains("Device scale"));
        });
        assert_eq!(visual.update(|w, _| w.window_bounds()), before);
    }
}
