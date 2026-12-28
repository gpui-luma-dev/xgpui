//! Desktop preference and per-window chrome have independent lifetimes.
use gpui::{App, Global, Subscription, Task, Window, WindowAppearance, WindowId};
use std::{
    collections::HashMap,
    rc::{Rc, Weak},
};

#[cfg(target_os = "linux")]
#[path = "appearance/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "appearance/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "appearance/windows.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    pub fn read() -> Option<gpui::WindowAppearance> {
        None
    }
}

/// Desktop preference independent of GPUI application and window overrides.
pub trait SystemAppearance {
    /// Returns None for an unavailable or unspecified desktop preference.
    fn system_appearance(&self) -> Option<WindowAppearance>;
    /// Observe changes without an initial callback. Drop the subscription to stop.
    fn observe_system_appearance(
        &mut self,
        callback: impl FnMut(&mut App) + 'static,
    ) -> Subscription;
}

struct Desktop {
    value: Option<WindowAppearance>,
    watcher: Weak<Task<()>>,
}
impl Global for Desktop {}

fn publish(cx: &mut App, value: Option<WindowAppearance>) {
    if cx.global::<Desktop>().value != value {
        cx.global_mut::<Desktop>().value = value;
    }
}

impl SystemAppearance for App {
    fn system_appearance(&self) -> Option<WindowAppearance> {
        if let Some(desktop) = self.try_global::<Desktop>()
            && desktop.watcher.strong_count() > 0
        {
            return desktop.value;
        }
        if self.is_test() {
            None
        } else {
            platform::read()
        }
    }

    fn observe_system_appearance(
        &mut self,
        mut callback: impl FnMut(&mut App) + 'static,
    ) -> Subscription {
        let watcher = self
            .try_global::<Desktop>()
            .and_then(|d| d.watcher.upgrade())
            .unwrap_or_else(|| {
                let value = self.system_appearance();
                let watcher = Rc::new(self.spawn(async |cx| {
                    if cx.is_test() {
                        return;
                    }
                    #[cfg(target_os = "linux")]
                    platform::watch(cx).await;
                    #[cfg(not(target_os = "linux"))]
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(500))
                            .await;
                        let value = platform::read();
                        cx.update(|cx| publish(cx, value));
                    }
                }));
                self.set_global(Desktop {
                    value,
                    watcher: Rc::downgrade(&watcher),
                });
                watcher
            });
        // The last observer releases the shared task, including for detached subscriptions.
        self.observe_global::<Desktop>(move |cx| {
            let _keep_alive = &watcher;
            callback(cx);
        })
    }
}

/// Appearance for shell chrome. GPUI continues to own the application fallback.
pub trait ShellWindowAppearance {
    /// Force this window's chrome, or pass None to resume following the app.
    fn set_shell_appearance(&mut self, appearance: Option<WindowAppearance>, cx: &mut App);
    /// The explicit choice, independent of the current app appearance.
    fn shell_appearance_override(&self, cx: &App) -> Option<WindowAppearance>;
    /// The resolved appearance for this window's shell.
    fn shell_appearance(&self, cx: &App) -> WindowAppearance {
        self.shell_appearance_override(cx)
            .unwrap_or_else(|| cx.window_appearance())
    }
}

struct Override {
    value: WindowAppearance,
    #[cfg(target_os = "windows")]
    _reapply: Subscription,
}

struct Overrides {
    windows: HashMap<WindowId, Override>,
    _closed: Subscription,
}
impl Global for Overrides {}

impl ShellWindowAppearance for Window {
    fn shell_appearance_override(&self, cx: &App) -> Option<WindowAppearance> {
        cx.try_global::<Overrides>()?
            .windows
            .get(&self.window_handle().window_id())
            .map(|entry| entry.value)
    }

    fn set_shell_appearance(&mut self, appearance: Option<WindowAppearance>, cx: &mut App) {
        if self.shell_appearance_override(cx) == appearance {
            return;
        }
        if !cx.has_global::<Overrides>() {
            let closed = cx.on_window_closed(|cx, id| {
                cx.global_mut::<Overrides>().windows.remove(&id);
            });
            cx.set_global(Overrides {
                windows: HashMap::new(),
                _closed: closed,
            });
        }
        let id = self.window_handle().window_id();
        let windows = &mut cx.global_mut::<Overrides>().windows;
        if let Some(value) = appearance {
            windows
                .entry(id)
                .and_modify(|entry| entry.value = value)
                .or_insert_with(|| Override {
                    value,
                    // GPUI can overwrite DWM from its message loop after an app or host change.
                    #[cfg(target_os = "windows")]
                    _reapply: self.observe_window_appearance(|window, cx| {
                        if let Some(value) = window.shell_appearance_override(cx) {
                            platform::apply(window, Some(value), cx);
                        }
                    }),
                });
        } else {
            windows.remove(&id);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        platform::apply(self, appearance, cx);
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AppContext, EmptyView, TestAppContext,
        WindowAppearance::{Dark, Light},
    };
    use std::cell::RefCell;

    #[gpui::test]
    fn system_changes_are_scoped_and_deduplicated(cx: &mut TestAppContext) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let observe = |app: &mut App| {
            let seen = seen.clone();
            app.observe_system_appearance(move |app| {
                seen.borrow_mut().push(app.system_appearance())
            })
        };
        let first = cx.update(observe);
        let second = cx.update(observe);
        cx.run_until_parked();
        assert!(seen.borrow().is_empty());
        cx.update(|app| publish(app, Some(Light)));
        drop(first);
        cx.update(|app| publish(app, Some(Light)));
        let window = cx.add_window(|_, _| EmptyView);
        cx.update_window(*window, |_, window, app| {
            app.set_window_appearance(Some(Dark));
            window.set_shell_appearance(Some(Light), app);
            window.set_shell_appearance(None, app);
            assert_eq!(app.system_appearance(), Some(Light));
        })
        .unwrap();
        cx.update(|app| publish(app, Some(Dark)));
        cx.update(|app| publish(app, Some(Dark)));
        cx.update(|app| publish(app, None));
        assert_eq!(*seen.borrow(), [Some(Light), Some(Light), Some(Dark), None]);
        drop(second);
        cx.update(|app| {
            assert!(app.global::<Desktop>().watcher.upgrade().is_none());
            publish(app, Some(Light));
        });
        assert_eq!(seen.borrow().len(), 4);
    }

    #[gpui::test]
    fn windows_clear_independently_and_release_overrides_on_close(cx: &mut TestAppContext) {
        let first = cx.add_window(|_, _| EmptyView);
        let second = cx.add_window(|_, _| EmptyView);
        cx.update_window(*first, |_, window, app| {
            assert_eq!(window.shell_appearance(app), app.window_appearance());
            window.set_shell_appearance(Some(Light), app);
            assert_eq!(window.shell_appearance_override(app), Some(Light));
            window.set_shell_appearance(Some(Dark), app);
        })
        .unwrap();
        cx.update_window(*second, |_, window, app| {
            window.set_shell_appearance(Some(Light), app);
            assert_eq!(window.shell_appearance(app), Light);
        })
        .unwrap();
        cx.update_window(*first, |_, window, app| {
            assert_eq!(window.shell_appearance(app), Dark);
            window.set_shell_appearance(None, app);
            assert_eq!(window.shell_appearance_override(app), None);
            assert_eq!(window.shell_appearance(app), app.window_appearance());
        })
        .unwrap();
        cx.update_window(*second, |_, window, app| {
            assert_eq!(window.shell_appearance_override(app), Some(Light));
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|app| assert!(app.global::<Overrides>().windows.is_empty()));
    }
}
