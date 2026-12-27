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
