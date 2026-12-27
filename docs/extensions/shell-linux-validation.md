# Shell Lab Linux validation for #149

## Mixed DPI on Wayland

Tested on Fedora 45, kernel 7.3.11-300.fc45.x86_64, Mesa 26.3.2, with
Shell Lab running with `--client-decorations --standard-titlebar`.
Both sessions used virtual outputs on isolated session buses. Compare the
lab's **Display bounds**, **Content viewport** and **Device scale** with
the compositor's logical layout after each move.

| Compositor | Layout and observed result |
| --- | --- |
| GNOME Shell / Mutter 51.2, headless | Moved from 1920 × 1200 at 100% to 2400 × 1500 at 125% and back. The second output started at logical x=1920 and measured 1920 × 1200. Double-clicking the maximized title bar restored the 1060 × 820 floating viewport. |
| KWin 6.8.4, virtual backend | Moved between two 1920 × 1200 outputs. At x=1920 the second output measured 1536 × 960 at 125% and 1280 × 800 at 150%. The maximized viewport followed the logical size. Clicking Restore worked at 125%. |

Both compositors also handled live changes between 125% and 150%.
On GNOME, swapping the display order put the 1920 × 1200 output at
x=2400 and preserved that origin at both scales. On KWin the 800-pixel
logical height at 150% constrained the floating window, so compare the
viewport with the compositor's configure request plus frame insets.

The regression test `fractional_output_bounds_use_desktop_coordinates`
covers the output origin, negative offsets and scale fallback. Physical
mixed-DPI displays, XWayland and compositors without xdg-output v3 remain
unverified by this run.

## Wayland decoration negotiation

On the same Fedora 45 stack, ran the default Shell Lab (server request,
app toolbar) and `--client-decorations --standard-titlebar` on isolated
1920 × 1200 outputs. Switched **Request Server** and **Request Client**
repeatedly. Compared AT-SPI window controls with Wayland configure events,
window geometry and KWin's frame and client rectangles.

- GNOME Shell / Mutter 51.2 offered no xdg-decoration manager. Both
  requests kept one client Close button and a 5-pixel floating frame inset.
- KWin 6.8.4 supplied a 28-pixel title bar in server mode and no title bar
  in client mode. The standard window kept its 1050 × 810 frame through
  repeated switches. The client area was 1050 × 782 in server mode and
  1050 × 810 in client mode. The 5-pixel shadow inset returned on the
  first client configure. No client window controls appeared in server mode.
- The standard window also switched modes while maximized and restored
  from fullscreen after both requests. The lab toolbar kept its app actions
  across mode changes. The headless test
  `negotiated_frame_owns_the_title_and_controls_but_keeps_lab_actions`
  checks that the toolbar omits its window title when the compositor owns it.

## Text editing, shortcuts and focus

Ran Text Lab with `--workload composition` on isolated GNOME Shell 51.2
and KWin 6.8.4 Wayland sessions. The native and Parley backends both
passed this regression check using compositor keyboard events and private
clipboards.

1. In the first field, type `abc`, press Left and Backspace, then press Tab.
2. Type `x`, press Shift+Tab and use Ctrl+A, Ctrl+C. The clipboard should
   contain `ac`. Before the fix both desktops returned `acx`.
3. Press Tab and repeat Ctrl+A, Ctrl+C. The clipboard should contain `x`.

With the native backend, also verified Shift+Right selection, replacement,
cut, paste and pointer focus. Shift+Tab from the first field reached the
GNOME client header. With KWin server decorations it wrapped to the second
field. A temporary build requesting client decorations on both desktops
counted one application action per Ctrl+K press, first in the editor and
then on a title-bar control. Typing while the control had focus left the
editor unchanged. The shortcut was only present in the test build.

The headless check is `tab_routes_editing_between_fields_and_shell_controls`.
Live input method composition and physical keyboard layouts were outside
this run.

## Live composition and screen reader access

Ran Text Lab with `--workload composition --backend native` in isolated
GNOME Shell 51.2 and KWin 6.8.4 Wayland sessions. Used IBus Anthy for
Japanese input and compared text-input-v3 events against AT-SPI.

1. Type `kana` and press Left during composition. Both desktops sent byte
   offset 3 in `かな`. The caret now reads back at character 1 instead of 2.
2. Convert `かな` with Space. GNOME requested a caret at the start. KWin
   selected bytes 0 through 6. AT-SPI reported the corresponding caret
   at 0 on GNOME and one selection ending at character 2 on KWin.
3. Convert `nihon` with Space and commit with Enter. Tab to the second
   field and commit `a`. On both desktops Orca announced “First field
   entry 日本” and “Second field entry あ” when revisiting the fields.
4. Click the second field during an uncommitted `かな` and enter `あ`.
   Mutter sent a null preedit and done before the pointer press, cancelling
   the composition. KWin left the composition active until the press, so
   the first field retained `かな`. Only `あ` appeared in the second field.

Before the fix neither editor appeared in the AT-SPI tree. Also checked
Shell Lab with `--client-decorations`. Orca announced the toolbar buttons
and Close on both desktops, plus Minimize and Maximize on KDE. These checks
used Orca speech output logs and virtual input. Audio playback, physical
keyboard layouts and other IME engines remain unverified.

## XWayland decorations, scaling and input

Tested Xwayland 24.1.15 on the Fedora 45 stack above with GNOME Shell
51.2 and KWin 6.8.4 on separate 1920 × 1200 virtual outputs. Unset
`WAYLAND_DISPLAY` for the labs and verified the X11 client IDs, frame
properties, window geometry and input focus on each private display.

- Start Shell Lab with `--client-decorations --standard-titlebar` at 125%.
  A floating client frame reported 6 device pixels on each edge. Double-click
  the header to maximize it. All four insets become zero and return on restore.
- Alternate **Request Server** and **Request Client** while floating and
  maximized. KWin restored its 28-pixel server title bar only after GPUI
  deleted `_GTK_FRAME_EXTENTS` before changing the Motif hints. Leaving the
  property set to zero previously produced a window with no title bar.
  Mutter added a 37-pixel server title bar and removed the parent frame in
  client mode. Its old frame extents could remain readable after removal,
  so verify the parent window as well as the property.
- Press Tab after requesting server decorations. Both desktops focused
  **Reset everything**. Previously Mutter moved focus off the application
  when it reparented the window. With Text Lab in front, changing Shell Lab
  decorations via AT-SPI left Text Lab focused on both desktops.
- Set `Xft.dpi` to 120 and 144 in turn, relaunching Text Lab with
  `--workload composition --backend native` and no GPUI scale override.
  Entry heights measured 47 and 57 device pixels. Type `abc`, Left,
  Backspace, Tab, `x`, Shift+Tab. The fields read `ac` and `x`. Click the
  second field, select all, type `y`, select all, copy, Shift+Tab, End and
  paste. Both desktops returned `acy` and `y`. Keep the virtual keyboard
  connected on GNOME to avoid losing the first key during device setup.

The X11 client case in `just window-probes linux` checks that switching to
server decorations clears cached insets immediately. A live window manager
is still needed to check the actual title bar and focus. These runs exercise
startup DPI settings on one virtual output. They do not cover physical
mixed-DPI moves, a standalone X11 session or a physical keyboard.

## Final nested desktop acceptance

On Fedora 45 with GNOME Shell 51.2 and KWin 6.8.4, ran the updated
`linux_windows` probe on each private 1920 × 1200 desktop. All 12 runs
passed. Each desktop ran native Wayland three times and Xwayland 24.1.15
at GPUI scales 1, 1.25 and 1.5. All six native traces passed
`.github/linux/wayland-protocol-check.sh` with `--require-activation`.

The previous probe failed on KWin because the Wayland shell keeps a
5-pixel client inset ready for a later decoration switch. The new probe
checks equal inner and outer bounds in server mode and smaller inner bounds
on floating client frames. Each window vetoes one close, updates its title,
renders again and accepts the next close. The probe checks both closures.

Also exercised Shell Lab with `--client-decorations --standard-titlebar`
on both native Wayland desktops using virtual pointer input, compositor
shortcuts, AT-SPI actions and Wayland traces.

- Changed the first window to compact size and a long title. Opened a
  second window, blocked its first close and closed it on the second try.
  The first window kept its own title.
- Resized the right edge and bottom-right corner, dragged the header and
  right-clicked it. Both compositors received the window menu request
  with the pointer press serial. Also verified the minimize request.
- Tiled left, maximized and restored. Each desktop returned to the resized
  1060 × 770 geometry with 5-pixel insets. Fullscreen and exit restored
  the same geometry.
- Activated **Preview Fullscreen** through AT-SPI. It sent no fullscreen
  request. **Fullscreen** and **Exit fullscreen** sent the real requests.
  The preview and window command previously shared an accessible name.

These are virtual desktop results. Physical monitor moves, Ubuntu GNOME,
standalone X11, minimal compositors, Windows and macOS were outside this
run. The local machine lacked Weston, Xvfb and Openbox, so the CI wrapper
was not run locally.

## Linux Diagnostics

Run `just shell linux-diagnostics` or select **Linux Diagnostics** in Shell
Lab. Switch back with **Shell Lab** to resize the window or try an override.
**Copy report** copies the current readings and recent events. On Wayland,
press a key or click inside the app before invoking Copy through assistive
technology. The compositor can reject clipboard requests without input.

The Wayland compositor name comes from the socket peer when available.
X11 shows the window manager, including when running under XWayland.
Preference sources describe the latest desktop read before lab overrides.
A missing source can coexist with a retained value. The configure panel
shows up to ten entries for this window from the last 64 across the app.
Wayland entries include configure serials. X11 sizes use device pixels.

Verified in isolated nested GNOME and KDE sessions on Fedora 45.

- Requested server decorations. GNOME negotiated client decorations and
  KWin negotiated server decorations. Compared serials with Wayland logs.
- Changed GNOME text scaling from 1.25 to 1.0 with the portal connected.
  Changed KDE's titlebar buttons with the portal unavailable. The view
  updated live and identified KConfig as the layout source.
- Checked single-column layout at 580 × 500, navigation through AT-SPI
  and clipboard contents on both desktops.
- Forced the X11 backend under XWayland at 1.25×. Verified GNOME Shell
  and KWin names, fractional bounds and ConfigureNotify events.

## Regression audit

Ran the `linux_windows` executable on nested GNOME Shell 51.2 and KWin
6.8.4, with both Wayland and XWayland on each desktop. All four runs
passed the two-window checks for painting, titles, decoration geometry,
close vetoes and color negotiation.

- On XWayland at 1.25×, requested fullscreen through `_NET_WM_STATE` with
  the standard client title bar. Before the fix, `_GTK_FRAME_EXTENTS`
  stayed at six device pixels per side. Both window managers now report
  zero on every edge in fullscreen and six again after exit.
- With the Settings interface absent on KDE, the lab continued retrying
  without repeated property-cache warnings. GNOME reported a connected
  portal. A private D-Bus test covers loss of the portal name, reacquisition
  and a live contrast change after reconnection.
- Headless regressions cover empty Wayland preedit updates and invalid
  button layouts. These cases were simulated separately from live input.
