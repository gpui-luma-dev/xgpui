# gamut-lab

`xgpui-gamut` lab for macOS Metal, Windows D3D11 and Linux Wayland with wide P3 surfaces and normal sRGB controls in one window.

```sh
cargo run --locked --config .cargo/validation.toml --manifest-path apps/xgpui-ext-lab/Cargo.toml --bin gamut-lab
```

[Controls, captures, tests and Windows CI builds](https://xgpui.dev/high-gamut-windows.html#run-gamut-lab).


## Instanced comparison

Run `cargo run --locked --config .cargo/validation.toml --manifest-path apps/xgpui-ext-lab/Cargo.toml --bin gamut-lab -- --instanced`
for direct main-pass solids, or add `--gradient` for mapped OkLab gradients.
Without these flags the lab retains the existing offscreen P3 producer path.
Both paths use the same overlays, opacity, backdrop, ordering and presentation
controls. `--sdr` selects the existing solid sRGB baseline. On Linux, use the interactive views and
`just window-probes color-mode` for presentation checks. With test support, Wayland
`render_to_image` returns a clipped sRGB preview and `render_to_linear_p3`
returns the wide window’s premultiplied FP16 working pixels. The Metal and D3D11 capture paths measure encoding
and readback time together.

## Window backgrounds

`just gamut backgrounds` starts wide output in a transparent window. The
`Background` button cycles Opaque, Transparent, Blurred and, on Windows, Mica
and Mica Alt. Unpainted areas show the desktop or backdrop, and the blue square
is a half-alpha P3 surface.

## Native color comparison

On macOS (Metal) or Windows (D3D11), run:

```sh
cargo run --locked --config .cargo/validation.toml --manifest-path apps/xgpui-ext-lab/Cargo.toml --bin color-lab
```

Move the window onto your P3 display. Confirm `Effective: WideGamutSdr` and
`Display wide gamut: Some(true)` in the header. Each interpolation model has a
mapped sRGB row and a native Display P3 row, using 32 discrete reference samples
shared with the Wasm demo. Click the colors, mapping, and alpha controls to compare.
The default red/green endpoints make the gamut difference especially visible.
Display capability and effective mode report negotiation, not measured calibration.

## Unsupported wide-gamut backends

On X11 and Wayland compositors without compatible P3 presentation, startup
falls back to the sRGB baseline and displays a notice. P3 switching is unavailable
when the backend does not support it. `--sdr` remains an explicit baseline option;
`--instanced` and `--gradient` do not force unsupported wide output.
