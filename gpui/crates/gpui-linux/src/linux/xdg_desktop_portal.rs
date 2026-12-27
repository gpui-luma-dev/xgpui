//! Provides a [calloop] event source from [XDG Desktop Portal] events
//!
//! This module uses the [ashpd] crate

use ashpd::desktop::settings::{Namespace, Setting};
use ashpd::zbus;
use calloop::channel::{Channel, Sender};
use calloop::{EventSource, Poll, PostAction, Readiness, Token, TokenFactory};
use futures::future::{Either, select};
use futures::{StreamExt, pin_mut};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[path = "desktop_settings.rs"]
mod desktop_settings;
use desktop_settings::Desktop;

use gpui::{BackgroundExecutor, Task, WindowAppearance};

pub enum Event {
    WindowAppearance(WindowAppearance),
    #[cfg_attr(feature = "x11", allow(dead_code))]
    CursorTheme(String),
    #[cfg_attr(feature = "x11", allow(dead_code))]
    CursorSize(u32),
    ButtonLayout(String),
    DesktopPreferences(gpui::DesktopPreferences),
}

/// Forwards desktop settings from the portal to the event loop.
///
/// Owns the task that listens to the portal, so removing the source from the loop cancels it and
/// releases its D-Bus subscriptions.
pub struct XDPEventSource {
    channel: Channel<Event>,
    _listener: Task<()>,
}

impl XDPEventSource {
    pub fn new(executor: &BackgroundExecutor) -> Self {
        let (sender, channel) = calloop::channel::channel();
        let listener = executor.spawn(async move {
            if let Err(error) = listen(sender).await {
                log::debug!("stopped listening to desktop portal settings: {error:#}");
            }
        });
        Self {
            channel,
            _listener: listener,
        }
    }
}

const NAMESPACES: [&str; 5] = [
    "org.freedesktop.appearance",
    "org.gnome.desktop.interface",
    "org.gnome.desktop.wm.preferences",
    "org.kde.kdeglobals.General",
    "org.kde.kdeglobals.KDE",
];

// Missing or disconnected portal services must not permanently disable live settings.
async fn listen(sender: Sender<Event>) -> anyhow::Result<()> {
    let session = desktop_settings::current();
    let mut previous = None;
    loop {
        let result = async {
            let connection = bounded(zbus::Connection::session()).await??;
            listen_on_bus(&sender, session, &mut previous, connection).await
        }
        .await;
        if let Err(error) = result {
            log::debug!("desktop settings bus unavailable; retrying: {error:#}");
            emit_fallback(&sender, session, &mut previous).await?;
            smol::Timer::after(Duration::from_secs(5)).await;
        }
    }
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";

async fn emit_fallback(
    sender: &Sender<Event>,
    session: Desktop,
    previous: &mut Option<Snapshot>,
) -> anyhow::Result<()> {
    let native = desktop_settings::read(session).await;
    log::debug!(target: "gpui_linux::settings", "Unavailable · retrying\n{}",
        Snapshot::default().sources(&native, session, false, false));
    let snapshot = native.with_last_known_window_settings(previous.as_ref());
    snapshot.emit_changes(previous.as_ref(), sender)?;
    *previous = Some(snapshot);
    Ok(())
}

async fn listen_on_bus(
    sender: &Sender<Event>,
    session: Desktop,
    previous: &mut Option<Snapshot>,
    connection: zbus::Connection,
) -> anyhow::Result<()> {
    // Subscribe before the first read, including when the portal hasn't started.
    // A restricted bus may allow Settings calls without allowing owner watches.
    let watch = bounded(async {
        zbus::fdo::DBusProxy::new(&connection)
            .await?
            .receive_name_owner_changed_with_args(&[(0, PORTAL)])
            .await
    })
    .await;
    let mut owners = match watch {
        Ok(Ok(stream)) => Either::Left(stream),
        _ => Either::Right(futures::stream::pending()),
    };
    loop {
        {
            let read = listen_session(sender, previous, session, &connection);
            pin_mut!(read);
            match select(owners.next(), read).await {
                Either::Left((Some(change), _)) => {
                    // A replacement owner needs a fresh Settings proxy and snapshot.
                    if change.args()?.new_owner().is_some() {
                        continue;
                    }
                }
                Either::Left((None, _)) => anyhow::bail!("desktop portal owner stream closed"),
                Either::Right((result, _)) => {
                    if let Err(error) = result {
                        log::debug!("desktop settings unavailable; retrying: {error:#}");
                    }
                }
            }
        }
        emit_fallback(sender, session, previous).await?;
        // Keep the retry for absent interfaces and unresponsive providers, but
        // wake immediately when a portal appears without sending SettingChanged.
        if let Either::Left((None, _)) =
            select(owners.next(), smol::Timer::after(Duration::from_secs(5))).await
        {
            anyhow::bail!("desktop portal owner stream closed");
        }
    }
}

async fn listen_session(
    sender: &Sender<Event>,
    previous: &mut Option<Snapshot>,
    session: Desktop,
    connection: &zbus::Connection,
) -> anyhow::Result<()> {
    // Both operations exist since Settings v1. Avoid the version lookup
    // and property cache, which warn on every retry if Settings is absent.
    let settings = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(connection)
        .destination(PORTAL)?
        .path("/org/freedesktop/portal/desktop")?
        .interface("org.freedesktop.portal.Settings")?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    // Subscribe before reading so an intervening preference change is not lost.
    let changes = bounded(settings.receive_signal("SettingChanged")).await??;
    pin_mut!(changes);
    let mut fallback = desktop_settings::read(session).await;
    let mut refreshed = Instant::now();
    loop {
        if refreshed.elapsed() >= Duration::from_secs(15) {
            fallback = desktop_settings::read(session).await;
            refreshed = Instant::now();
        }
        let values = bounded(settings.call("ReadAll", &NAMESPACES.as_slice())).await??;
        let snapshot = Snapshot::from_settings(&values, &fallback, session);
        snapshot.emit_changes(previous.as_ref(), sender)?;
        *previous = Some(snapshot);
        // Periodic refresh detects native changes and removed settings even when
        // no SettingChanged signal is delivered. Unrelated namespaces do not redraw.
        let refresh = smol::Timer::after(Duration::from_secs(15));
        pin_mut!(refresh);
        loop {
            match select(changes.next(), &mut refresh).await {
                Either::Left((Some(message), _)) => {
                    if let Ok(setting) = message.body().deserialize::<Setting>()
                        && NAMESPACES.contains(&setting.namespace())
                    {
                        break;
                    }
                }
                Either::Left((None, _)) => anyhow::bail!("desktop settings stream closed"),
                Either::Right(_) => break,
            }
        }
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "portal I/O needs a real timeout independent of the UI scheduler"
)]
async fn bounded<T>(future: impl std::future::Future<Output = T>) -> anyhow::Result<T> {
    pin_mut!(future);
    match select(future, Box::pin(smol::Timer::after(Duration::from_secs(5)))).await {
        Either::Left((value, _)) => Ok(value),
        Either::Right(_) => anyhow::bail!("desktop settings request timed out"),
    }
}

#[derive(Debug, Default, PartialEq)]
struct Snapshot {
    preferences: gpui::DesktopPreferences,
    appearance: Option<WindowAppearance>,
    cursor_theme: Option<String>,
    cursor_size: Option<u32>,
    button_layout: Option<String>,
}

impl Snapshot {
    fn from_settings(values: &HashMap<String, Namespace>, native: &Self, session: Desktop) -> Self {
        let appearance = "org.freedesktop.appearance";
        let interface = "org.gnome.desktop.interface";
        let wm = "org.gnome.desktop.wm.preferences";
        let accent =
            value::<(f64, f64, f64)>(values, appearance, "accent-color").and_then(|(r, g, b)| {
                [r, g, b]
                    .iter()
                    .all(|c| c.is_finite() && (0.0..=1.0).contains(c))
                    .then_some([r as f32, g as f32, b as f32])
            });
        let high_contrast = preference(value(values, appearance, "contrast"));
        // Both desktop portals can be active. Try the current desktop's
        // namespace and native reader before borrowing the other one's defaults.
        let font = |namespace, key| {
            value::<String>(values, namespace, key).filter(|s| !s.trim().is_empty())
        };
        let gnome_font = font(interface, "font-name");
        let kde_font = font("org.kde.kdeglobals.General", "font");
        let gnome_motion = value::<bool>(values, interface, "enable-animations").map(|v| !v);
        let kde_motion =
            value::<String>(values, "org.kde.kdeglobals.KDE", "AnimationDurationFactor")
                .and_then(|s| desktop_settings::reduced_motion(&s));
        let (font, other_font, motion, other_motion) = if session == Desktop::Kde {
            (kde_font, gnome_font, kde_motion, gnome_motion)
        } else {
            (gnome_font, kde_font, gnome_motion, kde_motion)
        };
        let reduced_motion = preference(value(values, appearance, "reduced-motion")).or(motion);
        let text_scale =
            value::<f64>(values, interface, "text-scaling-factor").and_then(text_scale_factor);
        let portal = Self {
            preferences: gpui::DesktopPreferences {
                accent_color: accent,
                high_contrast,
                reduced_motion,
                text_scale,
                font,
                titlebar_double_click: action(value(values, wm, "action-double-click-titlebar")),
                titlebar_middle_click: action(value(values, wm, "action-middle-click-titlebar")),
                titlebar_right_click: action(value(values, wm, "action-right-click-titlebar")),
            },
            appearance: match value::<u32>(values, appearance, "color-scheme") {
                Some(1) => Some(WindowAppearance::Dark),
                Some(0 | 2) => Some(WindowAppearance::Light),
                _ => None,
            },
            cursor_theme: value(values, interface, "cursor-theme"),
            cursor_size: value::<i32>(values, interface, "cursor-size")
                .filter(|size| (1..=512).contains(size))
                .map(|size| size as u32),
            button_layout: value::<String>(values, wm, "button-layout")
                .filter(|layout| gpui::WindowButtonLayout::parse(layout).is_ok()),
        };
        log::debug!(target: "gpui_linux::settings", "Connected\n{}",
            portal.sources(native, session, other_font.is_some(), other_motion.is_some()));
        let mut snapshot = portal.with_fallback(native, session);
        snapshot.preferences.font = snapshot.preferences.font.or(other_font);
        snapshot.preferences.reduced_motion = snapshot.preferences.reduced_motion.or(other_motion);
        snapshot
    }

    // Trace availability before merging. Equal portal and native values
    // cannot tell us which provider actually won after the merge.
    fn sources(
        &self,
        native: &Self,
        session: Desktop,
        other_font: bool,
        other_motion: bool,
    ) -> String {
        let p = &self.preferences;
        let n = &native.preferences;
        let kde = session == Desktop::Kde;
        let native_name = match session {
            Desktop::Gnome => "GSettings",
            Desktop::Kde => "KConfig",
            Desktop::Other => "Native",
        };
        let standard = |portal: bool, local: bool| match (portal, local) {
            (true, _) => "Portal",
            (_, true) => native_name,
            _ => "Unavailable",
        };
        let wm = |portal: bool, local: bool| {
            if kde && local {
                native_name
            } else {
                standard(portal, local)
            }
        };
        let font = p.font.is_some() || (n.font.is_none() && other_font);
        let motion = p.reduced_motion.is_some() || (n.reduced_motion.is_none() && other_motion);
        let appearance = standard(self.appearance.is_some(), native.appearance.is_some());
        let layout = wm(self.button_layout.is_some(), native.button_layout.is_some());
        let double = wm(
            p.titlebar_double_click.is_some(),
            n.titlebar_double_click.is_some(),
        );
        let middle = wm(
            p.titlebar_middle_click.is_some(),
            n.titlebar_middle_click.is_some(),
        );
        let right = wm(
            p.titlebar_right_click.is_some(),
            n.titlebar_right_click.is_some(),
        );
        let accent = standard(p.accent_color.is_some(), n.accent_color.is_some());
        let contrast = standard(p.high_contrast.is_some(), n.high_contrast.is_some());
        let scale = standard(p.text_scale.is_some(), n.text_scale.is_some());
        let font = standard(font, n.font.is_some());
        let motion = standard(motion, n.reduced_motion.is_some());
        format!(
            "Appearance · {appearance}\nAccent · {accent}\nContrast · {contrast}\n\
            Motion · {motion}\nText scale · {scale}\nFont · {font}\nLayout · {layout}\n\
            Double click · {double}\nMiddle click · {middle}\nRight click · {right}"
        )
    }

    // During a portal outage preserve legacy appearance/layout/cursor state if
    // the native reader cannot supply it. Optional extra preferences remain honest
    // about current availability instead of retaining stale accessibility values.
    fn with_last_known_window_settings(mut self, previous: Option<&Self>) -> Self {
        if let Some(old) = previous {
            self.appearance = self.appearance.or(old.appearance);
            self.button_layout = self.button_layout.or_else(|| old.button_layout.clone());
            self.cursor_theme = self.cursor_theme.or_else(|| old.cursor_theme.clone());
            self.cursor_size = self.cursor_size.or(old.cursor_size);
        }
        self
    }

    // Fill each absent value independently. Explicit false, black, and no-action win.
    fn with_fallback(mut self, fallback: &Self, session: Desktop) -> Self {
        let p = &mut self.preferences;
        let f = &fallback.preferences;
        p.accent_color = p.accent_color.or(f.accent_color);
        p.high_contrast = p.high_contrast.or(f.high_contrast);
        p.reduced_motion = p.reduced_motion.or(f.reduced_motion);
        p.text_scale = p.text_scale.or(f.text_scale);
        p.font = p.font.take().or_else(|| f.font.clone());
        // Like the button layout, these portal keys are GNOME-specific.
        // Prefer each supported KWin action independently, including Nothing.
        let action = |portal: Option<gpui::TitlebarAction>,
                      native: Option<gpui::TitlebarAction>| {
            if session == Desktop::Kde {
                native.or(portal)
            } else {
                portal.or(native)
            }
        };
        p.titlebar_double_click = action(p.titlebar_double_click, f.titlebar_double_click);
        p.titlebar_middle_click = action(p.titlebar_middle_click, f.titlebar_middle_click);
        p.titlebar_right_click = action(p.titlebar_right_click, f.titlebar_right_click);
        self.appearance = self.appearance.or(fallback.appearance);
        self.cursor_theme = self.cursor_theme.or_else(|| fallback.cursor_theme.clone());
        self.cursor_size = self.cursor_size.or(fallback.cursor_size);
        // The portal layout belongs to the GNOME namespace. On Plasma it
        // can report GTK defaults even when the user customized KWin.
        if (session == Desktop::Kde || self.button_layout.is_none())
            && let Some(layout) = &fallback.button_layout
        {
            self.button_layout = Some(layout.clone());
        }
        self
    }

    fn emit_changes(&self, previous: Option<&Self>, sender: &Sender<Event>) -> anyhow::Result<()> {
        if previous.is_none_or(|old| old.preferences != self.preferences) {
            sender.send(Event::DesktopPreferences(self.preferences.clone()))?;
        }
        if previous.is_none_or(|old| old.appearance != self.appearance) {
            sender.send(Event::WindowAppearance(
                self.appearance.unwrap_or(WindowAppearance::Light),
            ))?;
        }
        if previous.is_none_or(|old| old.button_layout != self.button_layout) {
            sender.send(Event::ButtonLayout(
                self.button_layout
                    .clone()
                    .unwrap_or_else(|| ":minimize,maximize,close".into()),
            ))?;
        }
        if previous.is_none_or(|old| old.cursor_theme != self.cursor_theme)
            && let Some(theme) = &self.cursor_theme
        {
            sender.send(Event::CursorTheme(theme.clone()))?;
        }
        if previous.is_none_or(|old| old.cursor_size != self.cursor_size)
            && let Some(size) = self.cursor_size
        {
            sender.send(Event::CursorSize(size))?;
        }
        Ok(())
    }
}

fn value<T: TryFrom<ashpd::zbus::zvariant::OwnedValue>>(
    values: &HashMap<String, Namespace>,
    namespace: &str,
    key: &str,
) -> Option<T> {
    values
        .get(namespace)?
        .get(key)?
        .try_clone()
        .ok()?
        .try_into()
        .ok()
}

const MIN_TEXT_SCALE_FACTOR: f32 = 0.5;
const MAX_TEXT_SCALE_FACTOR: f32 = 3.;

/// A desktop text scale clamped to a usable range, or `None` when it isn't a positive number.
///
/// The same range as core's `Platform::text_scale_factor`, so that
/// `DesktopPreferences::text_scale` and `App::text_scale_factor` report the same value.
fn text_scale_factor(value: f64) -> Option<f32> {
    if !value.is_finite() || value <= 0. {
        return None;
    }
    Some((value as f32).clamp(MIN_TEXT_SCALE_FACTOR, MAX_TEXT_SCALE_FACTOR))
}

fn preference(value: Option<u32>) -> Option<bool> {
    match value {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

fn action(value: Option<String>) -> Option<gpui::TitlebarAction> {
    use gpui::TitlebarAction;
    match value.as_deref()? {
        "none" => Some(TitlebarAction::None),
        "toggle-maximize" => Some(TitlebarAction::ToggleMaximize),
        "minimize" => Some(TitlebarAction::Minimize),
        "menu" => Some(TitlebarAction::Menu),
        // Other desktop actions have no portable GPUI operation yet.
        _ => None,
    }
}

impl EventSource for XDPEventSource {
    type Event = Event;
    type Metadata = ();
    type Ret = ();
    type Error = anyhow::Error;

    fn process_events<F>(
        &mut self,
        readiness: Readiness,
        token: Token,
        mut callback: F,
    ) -> Result<PostAction, Self::Error>
    where
        F: FnMut(Self::Event, &mut Self::Metadata) -> Self::Ret,
    {
        self.channel.process_events(readiness, token, |evt, _| {
            if let calloop::channel::Event::Msg(msg) = evt {
                (callback)(msg, &mut ())
            }
        })?;

        Ok(PostAction::Continue)
    }

    fn register(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.channel.register(poll, token_factory)?;

        Ok(())
    }

    fn reregister(
        &mut self,
        poll: &mut Poll,
        token_factory: &mut TokenFactory,
    ) -> calloop::Result<()> {
        self.channel.reregister(poll, token_factory)?;

        Ok(())
    }

    fn unregister(&mut self, poll: &mut Poll) -> calloop::Result<()> {
        self.channel.unregister(poll)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashpd::zbus::zvariant::{OwnedValue, Value};

    fn owned(value: impl Into<Value<'static>>) -> OwnedValue {
        value.into().try_into().unwrap()
    }

    #[derive(Default)]
    struct MockSettings {
        version_reads: std::sync::atomic::AtomicUsize,
        contrast: u32,
    }

    #[ashpd::zbus::interface(name = "org.freedesktop.portal.Settings", crate = "ashpd::zbus")]
    impl MockSettings {
        #[zbus(property)]
        fn version(&self) -> u32 {
            self.version_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            2
        }

        fn read_all(&self, _namespaces: Vec<String>) -> HashMap<String, Namespace> {
            HashMap::from([(
                NAMESPACES[0].into(),
                HashMap::from([("contrast".into(), owned(self.contrast))]),
            )])
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "private D-Bus integration test uses real I/O and a wall-clock deadline"
    )]
    fn portal_loss_and_return_interrupt_the_refresh_and_retry_timers() -> anyhow::Result<()> {
        smol::block_on(async {
            let (_bus, address) = super::super::test_bus::TestBus::start()?;
            let path = "/org/freedesktop/portal/desktop";
            let server = zbus::connection::Builder::address(address.as_str())?
                .serve_at(
                    path,
                    MockSettings {
                        contrast: 1,
                        ..Default::default()
                    },
                )?
                .name(PORTAL)?
                .build()
                .await?;
            let client = zbus::connection::Builder::address(address.as_str())?
                .build()
                .await?;
            let (sender, receiver) = calloop::channel::channel();
            let _listener = smol::spawn(async move {
                listen_on_bus(&sender, Desktop::Other, &mut None, client).await
            });
            let settings = server
                .object_server()
                .interface::<_, MockSettings>(path)
                .await?;
            for (step, expected) in [Some(true), None, Some(true), Some(false)]
                .into_iter()
                .enumerate()
            {
                if step == 1 {
                    server.release_name(PORTAL).await?;
                }
                if step == 2 {
                    server.request_name(PORTAL).await?;
                }
                if step == 3 {
                    settings.get_mut().await.contrast = 0;
                    server
                        .emit_signal(
                            None::<&str>,
                            path,
                            "org.freedesktop.portal.Settings",
                            "SettingChanged",
                            &(NAMESPACES[0], "contrast", Value::from(0u32)),
                        )
                        .await?;
                }
                let start = Instant::now();
                loop {
                    if let Ok(Event::DesktopPreferences(p)) = receiver.try_recv() {
                        assert_eq!(p.high_contrast, expected);
                        break;
                    }
                    anyhow::ensure!(
                        start.elapsed() < Duration::from_secs(3),
                        "no preference update at step {step}"
                    );
                    smol::Timer::after(Duration::from_millis(10)).await;
                }
            }
            assert_eq!(
                settings
                    .get()
                    .await
                    .version_reads
                    .load(std::sync::atomic::Ordering::Relaxed),
                0,
                "ReadAll and SettingChanged require no property lookups"
            );
            Ok(())
        })
    }

    #[test]
    fn kwin_layout_takes_priority_over_gnome_portal_layout_only_on_kde() {
        for (session, native, expected) in [
            (Desktop::Kde, Some("close:maximize"), "close:maximize"),
            (Desktop::Kde, Some(":"), ":"),
            (Desktop::Kde, None, "appmenu:close"),
            (Desktop::Gnome, Some("close:maximize"), "appmenu:close"),
        ] {
            let fallback = Snapshot {
                button_layout: native.map(str::to_owned),
                ..Default::default()
            };
            let portal = Snapshot {
                button_layout: Some("appmenu:close".into()),
                ..Default::default()
            };
            let source = if expected == "appmenu:close" {
                "Portal"
            } else {
                "KConfig"
            };
            assert!(
                portal
                    .sources(&fallback, session, false, false)
                    .lines()
                    .any(|line| line == format!("Layout · {source}"))
            );
            assert_eq!(
                portal
                    .with_fallback(&fallback, session)
                    .button_layout
                    .as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn titlebar_actions_follow_the_session_per_button() {
        use gpui::TitlebarAction::{Menu, Minimize, None as NoAction, ToggleMaximize};
        let mut native = Snapshot {
            preferences: gpui::DesktopPreferences {
                titlebar_double_click: Some(NoAction),
                titlebar_right_click: Some(Minimize),
                ..Default::default()
            },
            ..Default::default()
        };
        for (session, middle, expected) in [
            (Desktop::Kde, Some(Menu), [NoAction, Menu, Minimize]),
            (Desktop::Kde, None, [NoAction, NoAction, Minimize]),
            (Desktop::Gnome, Some(Menu), [ToggleMaximize, NoAction, Menu]),
        ] {
            native.preferences.titlebar_middle_click = middle;
            let portal = Snapshot {
                preferences: gpui::DesktopPreferences {
                    titlebar_double_click: Some(ToggleMaximize),
                    titlebar_middle_click: Some(NoAction),
                    titlebar_right_click: Some(Menu),
                    ..Default::default()
                },
                ..Default::default()
            };
            let p = portal.with_fallback(&native, session).preferences;
            assert_eq!(
                [
                    p.titlebar_double_click,
                    p.titlebar_middle_click,
                    p.titlebar_right_click
                ],
                expected.map(Some)
            );
        }
    }

    #[test]
    fn portal_values_win_per_field_and_removal_reveals_fallback() {
        let fallback = Snapshot {
            preferences: gpui::DesktopPreferences {
                accent_color: Some([1.0, 0.0, 0.0]),
                high_contrast: Some(true),
                reduced_motion: Some(true),
                font: Some("Desktop font".into()),
                titlebar_double_click: Some(gpui::TitlebarAction::ToggleMaximize),
                ..Default::default()
            },
            appearance: Some(WindowAppearance::Dark),
            ..Default::default()
        };
        let portal = Snapshot {
            preferences: gpui::DesktopPreferences {
                accent_color: Some([0.0; 3]),
                high_contrast: Some(false),
                titlebar_double_click: Some(gpui::TitlebarAction::None),
                ..Default::default()
            },
            appearance: Some(WindowAppearance::Light),
            ..Default::default()
        }
        .with_fallback(&fallback, Desktop::Gnome);
        assert_eq!(portal.preferences.accent_color, Some([0.0; 3]));
        assert_eq!(portal.preferences.high_contrast, Some(false));
        assert_eq!(
            portal.preferences.titlebar_double_click,
            Some(gpui::TitlebarAction::None)
        );
        assert_eq!(portal.preferences.font.as_deref(), Some("Desktop font"));
        assert_eq!(portal.appearance, Some(WindowAppearance::Light));
        let removed = Snapshot::default().with_fallback(&fallback, Desktop::Gnome);
        assert_eq!(removed, fallback);
        let unavailable = Snapshot::default().with_fallback(&Snapshot::default(), Desktop::Other);
        assert_eq!(unavailable.preferences, gpui::DesktopPreferences::default());
        let (sender, receiver) = calloop::channel::channel();
        removed.emit_changes(Some(&portal), &sender).unwrap();
        assert!(matches!(
            receiver.try_recv().unwrap(),
            Event::DesktopPreferences(_)
        ));
        assert!(matches!(
            receiver.try_recv().unwrap(),
            Event::WindowAppearance(WindowAppearance::Dark)
        ));
        removed.emit_changes(Some(&removed), &sender).unwrap();
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn outage_retains_legacy_window_settings_but_not_stale_optional_preferences() {
        let old = Snapshot {
            appearance: Some(WindowAppearance::Dark),
            button_layout: Some("close:".into()),
            preferences: gpui::DesktopPreferences {
                high_contrast: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        let unavailable = Snapshot::default().with_last_known_window_settings(Some(&old));
        assert_eq!(unavailable.appearance, old.appearance);
        assert_eq!(unavailable.button_layout, old.button_layout);
        assert_eq!(unavailable.preferences.high_contrast, None);
        let local = Snapshot {
            appearance: Some(WindowAppearance::Light),
            ..Default::default()
        }
        .with_last_known_window_settings(Some(&old));
        assert_eq!(local.appearance, Some(WindowAppearance::Light));
    }

    #[test]
    fn desktop_font_and_motion_follow_the_session_and_standard_motion_wins() {
        let kde_font = "DejaVu Sans,24,-1,5,50,0,0,0,0,0";
        let mut values = HashMap::from([
            (
                NAMESPACES[1].into(),
                HashMap::from([
                    ("font-name".into(), owned("Adwaita Sans 11")),
                    ("enable-animations".into(), owned(true)),
                ]),
            ),
            (
                NAMESPACES[3].into(),
                HashMap::from([("font".into(), owned(kde_font))]),
            ),
            (
                NAMESPACES[4].into(),
                HashMap::from([("AnimationDurationFactor".into(), owned("0"))]),
            ),
        ]);
        let native = Snapshot {
            preferences: gpui::DesktopPreferences {
                font: Some("Native font".into()),
                reduced_motion: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        for (session, font, reduced) in [
            (Desktop::Kde, kde_font, true),
            (Desktop::Gnome, "Adwaita Sans 11", false),
        ] {
            let p = Snapshot::from_settings(&values, &native, session).preferences;
            assert_eq!(p.font.as_deref(), Some(font));
            assert_eq!(p.reduced_motion, Some(reduced));
        }
        values.insert(
            NAMESPACES[0].into(),
            HashMap::from([("reduced-motion".into(), owned(0_u32))]),
        );
        let p = Snapshot::from_settings(&values, &native, Desktop::Kde).preferences;
        assert_eq!(p.reduced_motion, Some(false));
        values.retain(|key, _| key == NAMESPACES[1]);
        let p = Snapshot::from_settings(&values, &native, Desktop::Kde).preferences;
        assert_eq!(p.font.as_deref(), Some("Native font"));
        assert_eq!(p.reduced_motion, Some(true));
        let p = Snapshot::from_settings(&values, &Snapshot::default(), Desktop::Kde).preferences;
        assert_eq!(p.font.as_deref(), Some("Adwaita Sans 11"));
        assert_eq!(p.reduced_motion, Some(false));
    }

    #[test]
    fn snapshots_keep_explicit_false_and_none_distinct() {
        let values = HashMap::from([
            (
                NAMESPACES[0].into(),
                HashMap::from([
                    ("accent-color".into(), owned((0.25_f64, 0.5_f64, 1.0_f64))),
                    ("contrast".into(), owned(0_u32)),
                    ("reduced-motion".into(), owned(1_u32)),
                ]),
            ),
            (
                NAMESPACES[1].into(),
                HashMap::from([
                    ("text-scaling-factor".into(), owned(1.5_f64)),
                    ("font-name".into(), owned("Cantarell 11")),
                ]),
            ),
            (
                NAMESPACES[2].into(),
                HashMap::from([("action-double-click-titlebar".into(), owned("none"))]),
            ),
        ]);
        let p = Snapshot::from_settings(&values, &Snapshot::default(), Desktop::Other).preferences;
        assert_eq!(p.accent_color, Some([0.25, 0.5, 1.0]));
        assert_eq!(p.high_contrast, Some(false));
        assert_eq!(p.reduced_motion, Some(true));
        assert_eq!(p.text_scale, Some(1.5));
        assert_eq!(p.font.as_deref(), Some("Cantarell 11"));
        assert_eq!(p.titlebar_double_click, Some(gpui::TitlebarAction::None));
        assert_eq!(p.titlebar_middle_click, None);
        assert_eq!(
            Snapshot::from_settings(&HashMap::new(), &Snapshot::default(), Desktop::Other)
                .preferences,
            gpui::DesktopPreferences::default()
        );
    }

    #[test]
    fn invalid_types_ranges_and_unsupported_actions_fall_back_safely() {
        for accent in [(f64::NAN, 0.5, 0.5), (0.5, -0.1, 0.5), (0.5, 0.5, 1.1)] {
            let values = HashMap::from([(
                NAMESPACES[0].into(),
                HashMap::from([
                    ("accent-color".into(), owned(accent)),
                    ("contrast".into(), owned(9_u32)),
                ]),
            )]);
            let p =
                Snapshot::from_settings(&values, &Snapshot::default(), Desktop::Other).preferences;
            assert_eq!(p.accent_color, None);
            assert_eq!(p.high_contrast, None);
        }
        for scale in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
            let values = HashMap::from([(
                NAMESPACES[1].into(),
                HashMap::from([
                    ("text-scaling-factor".into(), owned(scale)),
                    ("cursor-size".into(), owned(-1_i32)),
                    ("font-name".into(), owned(42_u32)),
                ]),
            )]);
            let s = Snapshot::from_settings(&values, &Snapshot::default(), Desktop::Other);
            assert_eq!(s.preferences.text_scale, None);
            assert_eq!(s.preferences.font, None);
            assert_eq!(s.cursor_size, None);
        }
        let native = Snapshot {
            button_layout: Some("close:".into()),
            ..Default::default()
        };
        for (layout, expected) in [
            ("invalid", "close:"),
            ("", ""),
            (":", ":"),
            ("appmenu:close", "appmenu:close"),
        ] {
            let values = HashMap::from([(
                NAMESPACES[2].into(),
                HashMap::from([("button-layout".into(), owned(layout))]),
            )]);
            let s = Snapshot::from_settings(&values, &native, Desktop::Gnome);
            assert_eq!(s.button_layout.as_deref(), Some(expected));
        }
        assert_eq!(action(Some("unsupported".into())), None);
    }

    #[test]
    fn text_scale_factor_is_clamped_to_a_usable_range() {
        assert_eq!(text_scale_factor(1.0), Some(1.0));
        assert_eq!(text_scale_factor(1.25), Some(1.25));
        assert_eq!(text_scale_factor(2.0), Some(2.0));
        assert_eq!(text_scale_factor(0.1), Some(0.5), "clamped up");
        assert_eq!(text_scale_factor(10.0), Some(3.0), "clamped down");
        assert_eq!(text_scale_factor(0.0), None, "not a factor");
        assert_eq!(text_scale_factor(-1.0), None);
        assert_eq!(text_scale_factor(f64::NAN), None);
        assert_eq!(text_scale_factor(f64::INFINITY), None);
    }

    /// The portal's `text-scaling-factor` is clamped to 0.5..=3.0 (#583, decision D6), so
    /// `DesktopPreferences::text_scale` and `App::text_scale_factor` agree. A value that isn't
    /// a positive number is ignored so the native fallback can supply one.
    #[test]
    fn text_scaling_factor_is_clamped() {
        fn text_scale(scale: f64) -> Option<f32> {
            let values = HashMap::from([(
                NAMESPACES[1].into(),
                HashMap::from([("text-scaling-factor".into(), owned(scale))]),
            )]);
            Snapshot::from_settings(&values, &Snapshot::default(), Desktop::Other)
                .preferences
                .text_scale
        }
        assert_eq!(text_scale(1.25), Some(1.25));
        assert_eq!(text_scale(10.0), Some(3.0));
        assert_eq!(text_scale(0.1), Some(0.5));
        // Rejected rather than clamped.
        assert_eq!(text_scale(f64::NAN), None);
        assert_eq!(text_scale(f64::INFINITY), None);
        assert_eq!(text_scale(0.0), None);
        assert_eq!(text_scale(-1.25), None);
        // Above f32::MAX, or so small it rounds to 0.0 as f32: positive, so clamped.
        assert_eq!(text_scale(1e300), Some(3.0));
        assert_eq!(text_scale(1e-50), Some(0.5));

        // A rejected portal value reveals the native fallback's value.
        let fallback = Snapshot {
            preferences: gpui::DesktopPreferences {
                text_scale: Some(1.5),
                ..Default::default()
            },
            ..Default::default()
        };
        let values = HashMap::from([(
            NAMESPACES[1].into(),
            HashMap::from([("text-scaling-factor".into(), owned(f64::NAN))]),
        )]);
        let snapshot = Snapshot::from_settings(&values, &fallback, Desktop::Gnome);
        assert_eq!(snapshot.preferences.text_scale, Some(1.5));
    }

    #[test]
    fn unchanged_snapshots_do_not_notify_and_removal_clears_preferences() {
        let (sender, receiver) = calloop::channel::channel();
        let mut old = Snapshot::default();
        old.preferences.high_contrast = Some(true);
        old.emit_changes(Some(&old), &sender).unwrap();
        assert!(receiver.try_recv().is_err());
        Snapshot::default()
            .emit_changes(Some(&old), &sender)
            .unwrap();
        let Event::DesktopPreferences(p) = receiver.try_recv().unwrap() else {
            panic!("expected cleared desktop preferences");
        };
        assert_eq!(p.high_contrast, None);
        assert!(receiver.try_recv().is_err());
    }
}
