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
