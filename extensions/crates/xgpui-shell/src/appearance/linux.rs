use ashpd::desktop::settings::{ColorScheme, Settings};
use futures_lite::{StreamExt, future};
use gpui::{AsyncApp, WindowAppearance};
use std::time::Duration;

fn preference(scheme: ColorScheme) -> Option<WindowAppearance> {
    match scheme {
        ColorScheme::PreferDark => Some(WindowAppearance::Dark),
        ColorScheme::PreferLight => Some(WindowAppearance::Light),
        ColorScheme::NoPreference => None,
    }
}

pub fn read() -> Option<WindowAppearance> {
    // Bound the synchronous pre-window query even when the portal is unresponsive.
    async_io::block_on(future::race(
        async { preference(Settings::new().await.ok()?.color_scheme().await.ok()?) },
        async {
            async_io::Timer::after(Duration::from_millis(250)).await;
            None
        },
    ))
}

async fn listen(cx: &AsyncApp) -> ashpd::Result<()> {
    let settings = Settings::new().await?;
    // Subscribe before reading so a change during startup cannot be lost.
    let changes = settings.receive_color_scheme_changed().await?;
    let mut changes = std::pin::pin!(changes);
    let initial = preference(settings.color_scheme().await?);
    cx.update(|cx| super::publish(cx, initial));
    while let Some(scheme) = changes.next().await {
        cx.update(|cx| super::publish(cx, preference(scheme)));
    }
    Ok(())
}

pub async fn watch(cx: &AsyncApp) {
    loop {
        let _ = listen(cx).await;
        cx.update(|cx| super::publish(cx, None));
        cx.background_executor().timer(Duration::from_secs(5)).await;
    }
}
