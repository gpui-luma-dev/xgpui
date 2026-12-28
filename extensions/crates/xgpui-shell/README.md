# Desktop shell

`xgpui-shell` supplies window chrome built from GPUI elements. Use its shared Linux client frame, or compose your own title bar while retaining native platform structure. It does not load GTK, libadwaita or third-party widget themes.

## Add to an application

Add both crates:

```toml
[dependencies]
xgpui = "10.0.0"
xgpui-shell = "0.10.0"
```


```rust
use xgpui_shell::{ShellApp, ShellOptions, ShellWindowTitle};

// Inside an App callback; MyView is your application's Render implementation.
cx.open_shell_window(options, ShellOptions::default(), |window, cx| {
    window.set_shell_title("My application");
    cx.new(|_| MyView::new())
})?;
```
The returned handle refers to `ShellWindow`. Its `set_options` method updates that window's overrides. Set the initial title through `WindowOptions.titlebar.title`, or keep it synchronized with `set_shell_title`.

## System and window appearance

Import `SystemAppearance` on `App` and `ShellWindowAppearance` on `Window`. Read the desktop preference even before opening a window. Keep the subscription alive for as long as you need updates.

```rust
use gpui::{App, Subscription, Window, WindowAppearance};
use xgpui_shell::{ShellWindowAppearance, SystemAppearance};

fn watch(cx: &mut App) -> Subscription {
    println!("Initial preference {:?}", cx.system_appearance());
    cx.observe_system_appearance(|cx| {
        println!("New preference {:?}", cx.system_appearance());
    })
}

fn pin_dark(window: &mut Window, cx: &mut App) {
    window.set_shell_appearance(Some(WindowAppearance::Dark), cx);
    assert_eq!(window.shell_appearance(cx), WindowAppearance::Dark);
}
```

Pass `None` to `set_shell_appearance` to resume following `cx.window_appearance()`. GPUI resolves the application override and system fallback. Keep using `cx.set_window_appearance(...)` for application changes. Inspect the explicit window choice with `window.shell_appearance_override(cx)`. The shell preserves explicit palettes and leaves content theming to the application.

- macOS reads the user’s interface style and treats an absent dark setting as light. Setting the native window appearance can trigger normal GPUI window observers. Clearing it restores AppKit inheritance.
- Windows reads the system foreground color and reapplies the DWM dark title bar attribute after GPUI updates. Native support depends on Windows version and decoration settings. GPUI’s window getter continues to report GPUI’s own appearance.
- On macOS and Windows, subscribers share a 500 ms sampling timer. The getter returns the latest sample while subscribed. Changes within one interval may coalesce.
- Linux uses the XDG Settings portal. A synchronous initial query waits up to 250 ms. Keep a subscription to receive portal signals and read cached values during rendering. Compositor-owned decorations remain under desktop control.
- An unavailable or unspecified preference returns `None`. App and window overrides never generate system events. Dropping the last subscription stops monitoring.

Run `just shell platform-features`, choose **Open another window**, and pin opposite appearances. Change the application and desktop preferences separately and compare the host change counters. Clear each window with **Follow app**.

## Handle close requests

Use `window.on_window_should_close(cx, ...)` to check for unsaved changes. Returning `false` keeps the window open for both native close requests and shell controls. If you show an asynchronous prompt, call `window.remove_window()` after confirmation to finish closing without prompting again. App-drawn Close buttons can call `window.request_close(cx)` to run the same check.

In the shell lab, select **Window operations → Block next close**. The next close attempt leaves that window open and records an event. A second attempt closes it.

## Compose a title bar

Use `ShellApp::open_shell_window_with_titlebar` with a builder returning `(Entity<Titlebar>, Entity<Content>)`. Place title text or empty space inside `ShellDragRegion`; keep interactive buttons and inputs outside that drag region.

On Linux, `open_shell_window_with_titlebar` requests client decorations by default to avoid a second title bar above the app header. Explicit `WindowDecorations::Server` and `WindowDecorations::Client` requests are preserved. `open_shell_window` leaves the decoration request unchanged.

macOS retains native traffic lights. Windows uses app-composed content and shell controls. Linux/FreeBSD draw the client frame only when the platform reports client decorations; server decorations remain compositor-owned. Fullscreen suppresses the client frame. A decoration request is not proof that the compositor accepted it.

### Windows caption height

Set `ShellOptions::windows_titlebar_height` when opening an app-composed title bar
or replacing the window's options. For example, `Some(px(48.))` gives the title
bar and its caption buttons a minimum height of 48 logical pixels. The default
starts at 32 logical pixels and grows with text size and scale. The row grows
above the requested height when needed to fit larger text. Caption-button width
continues to follow text scale. If your code lists every `ShellOptions` field
explicitly, use `windows_titlebar_height: None` to keep the default.

Read the resolved metrics inside your title-bar view's `render` method:

```rust
use xgpui_shell::ShellWindow;

let metrics = window
    .root::<ShellWindow>()
    .flatten()
    .and_then(|root| root.read(cx).windows_titlebar_metrics(window, cx));
```

`height` and `centerline` let the app align its toolbar with the caption glyphs.
`left_inset` and `right_inset` describe the space the shell already reserves for
its buttons. `metrics` is `None` whenever the shell has no Windows caption row.
On Windows, run `just shell --compare-caption-heights` to open default and
48-pixel title bars side by side.

## Replace window-control artwork

A `ShellControlPresenter` replaces what the shell draws inside each window control (background, icon and hover/pressed/inactive treatment) without copying any window-management code:

```rust
use xgpui_shell::{ShellControl, ShellControlPresenter};

let presenter = ShellControlPresenter::new(|state, _window, _cx| {
    let icon = match state.control {
        ShellControl::Minimize => "icons/minimize.svg",
        ShellControl::Maximize => "icons/maximize.svg",
        ShellControl::Restore => "icons/restore.svg",
        ShellControl::Close => "icons/close.svg",
        // `ShellControl` is non-exhaustive; new controls may be added.
        _ => "icons/close.svg",
    };
    div()
        .size(px(24. * state.scale))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .when(state.hovered || state.pressed, |s| s.bg(rgb(state.colors.hover)))
        .child(svg().path(icon).size(px(16. * state.scale)).text_color(rgb(state.colors.text)))
        .into_any_element()
});
// Set it right after opening so it is in place before the first frame.
handle.update(cx, |shell, _, cx| shell.set_control_presenter(Some(presenter), cx))?;
```

Who owns what:

- **The shell** keeps control order, desktop-configured omissions, capability filtering, Maximize/Restore identity, the clickable target size, accessible names, pointer/keyboard/accessibility activation, drag isolation and the keyboard focus ring. Clicking a control never starts a window drag.
- **The presenter** draws everything inside the target. Its content is centered in the target and clipped to it; draw the icon smaller than `state.target_size` to keep a comfortable target. Don't attach click handlers in presenter content.
- `ShellControlState` carries the control, interaction and appearance state, resolved colors, logical scale, and target geometry. Use `target_bounds` to fill the rectangular Windows target and `target_size` to size square artwork to its shorter side. When `high_contrast` is set, the presenter supplies high-contrast artwork.
- `set_control_presenter(None)` restores the built-in look; you can swap presenters at runtime.
- `ClientFramePreview::control_presenter` previews the same artwork; preview controls stay inert (`state.preview` is `true`).

The presenter applies wherever the shell draws controls: Linux/FreeBSD client frames and Windows app-composed title bars. Native macOS traffic lights and compositor-owned decorations are unaffected.

On Windows the controls behave like native caption buttons, with or without a presenter: pointer presses go through Windows' caption-button handling (so Windows 11 shows Snap Layouts on Maximize, with no shell tooltip over it), and the controls are not Tab stops. Screen readers and other accessibility clients can still activate them. On Linux client frames the controls are Tab stops and respond to Enter and Space.

## Follow desktop preferences

`ShellOptions::default()` follows available desktop values. Explicit optional fields override them per window, including `Some(false)`, a black accent and `Some(TitlebarAction::None)`. Resetting an override restores desktop/default resolution.

The Linux backend reads accent, contrast, reduced motion, logical text scale, font descriptions and supported title-bar actions. Standard Settings portal values take precedence, including an explicit reduced-motion setting. For fonts and animation preferences, the backend checks the current desktop’s portal keys and native settings before trying the other desktop’s portal keys. Missing tools or settings leave fields unset. Existing appearance and button-layout APIs remain separate.

On GNOME, the client frame follows the window manager’s button layout. An empty layout or `:` hides all window buttons. If the Settings portal disconnects, the backend checks GSettings every five seconds and retains the last known layout when no value is available. With no layout from either source at startup, the frame defaults to minimize, maximize and close on the right, subject to window capabilities.

On KDE Plasma, the Linux backend reads KWin’s left and right button settings with `kreadconfig6` or `kreadconfig5`. If the KWin reader is unavailable, the portal’s GNOME layout is used when present. The frame follows the configured order of minimize, maximize and close, including empty sides. It skips spacers and KWin-specific actions. For double-click and active title-bar middle and right clicks, each supported KWin action (Nothing, Maximize, Minimize or Operations menu) takes precedence over the GNOME portal value. Missing or unsupported actions fall back individually to the portal and then to shell defaults. Per-window overrides take precedence over both sources.

The Linux backend watches the Settings portal’s D-Bus name. When the service disappears, the backend reads native settings and clears optional preferences that have no fallback. When the service returns, the backend subscribes again and reads a fresh snapshot, even if the new service sends no change signal.

The backend also refreshes native settings every 15 seconds while connected and retries after five seconds on failure. These timers cover sessions that restrict D-Bus notifications. Each portal request has a five-second timeout.

Desktop font descriptions style the shell title. Use `ShellOptions::resolved_preferences_for_app(cx)` for live title bars and previews. It uses GPUI’s additional text scale, so X11 windows whose DPI already includes the desktop setting apply it only once. Explicit `text_scale` overrides still set the logical multiplier (0.5–4). Use `resolved_preferences(&desktop)` for standalone snapshots with the raw desktop value. Reduced motion is exposed as policy; the static frame has no animations. Application content retains its own styling.

Core `App::desktop_preferences()` reads the snapshot, and `App::observe_desktop_preferences(...)` subscribes to changes. Keep the returned subscription alive. Other platforms currently return an empty optional snapshot.

## Try the lab

```sh
just labs --profile dev shell
# Linux: request a client frame
just labs --profile dev shell --client-decorations
# Test window dragging and double-click actions on the standard title bar
just labs --profile dev shell --client-decorations --standard-titlebar
# Check capabilities on a fixed-size window
just labs --profile dev shell --client-decorations --fixed-size
```

The lab shows detected and resolved preferences, per-window overrides and window state. Its client-frame preview is a simulation: preview controls never move, resize or close the host window.

See the [Shell Lab walkthrough](https://xgpui.dev/shell-lab.html) and [Linux provider details](https://xgpui.dev/shell-lab.html#linux-desktop-preferences).

## Limits and compatibility

This is the first published interface; APIs may change. Headless macOS, Windows and Linux CI passes, but it does not establish interactive GNOME/KDE acceptance, mixed-DPI behavior or screen-reader acceptance. Unsupported desktop actions remain unavailable; native macOS traffic-light artwork is not restyled.

The window-control presenter is additive: `ShellControl`, `ShellControlState`, `ShellControlPresenter`, `ShellWindow::set_control_presenter` and the `ClientFramePreview::control_presenter` field are new, and existing code compiles unchanged. It isn't a `ShellOptions` field, because adding a public field there would break apps that build `ShellOptions` field by field. `ShellControl` and `ShellControlState` are `#[non_exhaustive]`, so controls and fields can be added later; match `ShellControl` with a fallback arm. No core GPUI API changes.

Compared with the earlier local-only shell, scalar preference options are now optional overrides: use `Some(value)` for an explicit choice, or `..Default::default()` to follow the desktop. The new core APIs are additive, have default platform implementations and introduce no serialization format changes.

## GPUI public API changes: additions and compatibility

The shell uses additive core desktop-preference types, defaulted platform hooks and scoped App subscriptions. Existing platform implementers remain valid; no serialized representation changes. Its rendering and styling remain in this extension. These additions shipped in xgpui 3.1.0.

See [the core API ledger](https://xgpui.dev/gpui-public-api.html#desktop-preferences-for-shells) for the individual additions and why the backend seam belongs in core.

## App-owned shared chrome colors

Set `titlebar_background` for a background-only override, or `colors` for the
shared frame palette. Values are opaque sRGB `0xRRGGBB`; `Some(0)` means black.

```rust
use xgpui_shell::{ShellColors, ShellOptions};

let background_only = ShellOptions {
    titlebar_background: Some(0xececed),
    ..Default::default()
};
let themed = ShellOptions {
    colors: Some(ShellColors {
        header: 0x202020,
        text: 0xffffff,
        border: 0x505050,
        hover: 0x404040,
    }),
    accent: Some(0x80bfff),
    ..Default::default()
};
```

Resolution starts with the appearance/activation/high-contrast palette. `colors`
replaces that palette, then `titlebar_background` replaces its header. Explicit
colors win even in high contrast. The app owns contrast for custom palettes and
header backgrounds. On built-in headers, the keyboard focus ring uses the title
text color if the accent has less than 3:1 contrast against the header. High
contrast always uses the title text color. Read `ResolvedShellLook::focus` for
the displayed ring color and `ResolvedShellPreferences::accent` for the selected accent.
The palette covers shared frame borders, control foregrounds and hover treatment;
the header background includes reserved native-control space and trailing padding.
Application content keeps its own styling.

Resetting `titlebar_background` to `None` exposes `colors.header`, if supplied.
Resetting `colors` exposes the default palette, retaining any background override.
Resetting both restores desktop/default color resolution.

Supplied colors are literal values: the shell does not derive active/inactive or
light/dark variants. Update the returned shell handle on app theme changes and
window activation, retaining your observer subscriptions. For example, inside an
app view's setup callback:

```rust,ignore
let shell = shell_handle; // WindowHandle<ShellWindow> returned when opening
let activation = cx.observe_window_activation(window, move |_, window, cx| {
    let background = if window.is_window_active() { 0xececed } else { 0xf0f0f0 };
    // Use the same operation from your app's theme-change observer.
    cx.defer(move |cx| {
        let _ = shell.update(cx, |shell, _, cx| {
            shell.set_options(ShellOptions {
                titlebar_background: Some(background),
                ..Default::default()
            }, cx);
        });
    });
});
// Store `activation` in your view so it stays subscribed.
```

`set_options` replaces all overrides; pass all options you want to retain. It
redraws the existing content/titlebar entities without rebuilding them. This does
not recolor native macOS traffic lights, synchronize NSWindow appearance, change
native-control geometry, or theme compositor-owned decorations.

Compatibility: callers using exhaustive `ShellOptions` or
`ResolvedShellPreferences` literals must add `titlebar_background: None` and
`colors: None`. Options callers can instead use `..Default::default()`. There is
no serialization change and no new core GPUI API. These fields first shipped in
0.2.0; 0.3.0 keeps them alongside the window-control presenter.
