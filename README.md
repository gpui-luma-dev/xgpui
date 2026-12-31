# xgpui

XGPUI is a Rust UI framework built on [Zed’s GPUI](https://github.com/zed-industries/gpui).
It extends GPUI with wide-gamut rendering, custom shaders, GPU interop and
desktop window controls. Use it to build a photo editor, draw a zoomable canvas
or display frames from your own GPU engine.

**[Read the documentation](https://xgpui.dev/)** ·
**[Try the browser demos](https://xgpui.dev/examples/extensions/)**

## Releases and upgrades

[XGPUI 10.1.0](https://github.com/gpui-luma-dev/xgpui/releases/tag/release-2026-12-31-e24ce143dedd)
lets you paint a gradient background, focus ring or animated border directly on
a button. The effects follow the element’s bounds and rounded corners.
Try [Shader paints in your browser](https://xgpui.dev/examples/extensions/?demo=shader)
or [add a moving border to a button](https://xgpui.dev/extension-paints.html#box-paint).

**Upgrading from 10.0?** Existing builders keep working. If you construct or
match `Style` or `StyleRefinement` exhaustively, account for the new
[`box_paint` field](https://xgpui.dev/gpui-public-api.html#box-paint).
If you use both shader and gamut, update them together to `xgpui-shader` 0.12.0
and `xgpui-gamut` 0.13.0.

Upgrading from 9.x? Follow the [AccessKit migration guide](https://xgpui.dev/gpui-public-api.html#core-10-accesskit).
From 8.x, first update [SVG error handling](https://xgpui.dev/gpui-public-api.html#core-9-svg-error).
For earlier versions, work through the [migration guides](https://xgpui.dev/migration-guides.html)
in release order.

Platform and extension crates have their own version numbers. Check
[GitHub releases](https://github.com/gpui-luma-dev/xgpui/releases) for individual
crate updates and [What’s new](https://xgpui.dev/whats-new.html) for feature details.

## Extensions

Choose the [extension crates](https://xgpui.dev/extensions.html) you need.

| Task | Crates |
| --- | --- |
| Pan and zoom a canvas, edit paths and plot curves | `xgpui-canvas`, `xgpui-curve` |
| Convert colors, map gamuts and render in Display P3 | `xgpui-color`, `xgpui-gamut` |
| Paint gradients, animate borders and run shaders | `xgpui-shader` |
| Display frames from an external GPU engine | `xgpui-gpu-interop` |
| Preview images and video, and render full-color SVGs | `xgpui-media`, `xgpui-svg` |
| Lay out rich text and bidirectional paragraphs | `xgpui-parley` |
| Build custom title bars and respond to desktop preferences | `xgpui-shell` |

## Lookless UI controls: xgpui-luma

[xgpui-luma](https://xgpui-luma.dev) provides controls, layouts, focus management,
motion, color pickers and charts for XGPUI. Separate adapters provide Shadcn
and Radix styles.

Its **XGPUI Lab** app brings several extension labs together. The screenshots
below show continuous corners, GPU interop, a mesh gradient and an ocean shader.

<p>
  <img src="pages/images/corners.webp" width="49%" alt="Continuous Corners comparing circular and continuous rounding">
  <img src="pages/images/interop.webp" width="49%" alt="GPU Interop Lab comparing native Display P3 rendering with an sRGB preview">
  <br>
  <img src="pages/images/mesh.webp" width="49%" alt="Mesh Lattice showing a multicolor gradient with editable control points">
  <img src="pages/images/sea.webp" width="49%" alt="Shadertoy Seascape rendering ocean waves">
</p>

## How it works

- The framework and platform backends in `gpui/` are based on
  [gpui-unofficial 1.32.0](https://github.com/gpui-archipelago/gpui-unofficial)
  (Zed `v1.32.0`). Supporting crates come from the matching registry packages.
  [`upstream.json`](upstream.json) records the source commit and package versions.
- The local `tools/release-sync` tool imports a selected release onto a review
  branch, keeping it separate from local development.
- Release updates are reviewed and integrated into `main`. Documentation,
  tooling and experimental changes live alongside the captured code.

## Build

Run these commands from the repository root.

```sh
just                 # List sample apps and development commands.
just build           # Build optimized native libraries.
just shader          # Launch the shader examples.
just paint box       # Explore fills, borders and layered effects.
just shader borders  # Compare timing for five border effects.
```

On Linux, install the system packages and Rust first with
`scripts/linux_setup.sh` and `scripts/linux_rust.sh`, then check the machine with
`scripts/linux_doctor.sh`; see [Linux setup](docs/LINUX-SETUP.md).

Recipes use Bash (on Windows, Git for Windows Bash must be on PATH).
Without just, use `cargo build --release --locked`.

`just labs build` builds the unpublished extension labs and benchmarks from
`apps/xgpui-ext-lab/`. See [Labs & benchmarks](https://xgpui.dev/extension-lab.html)
for targets, launch commands and why the lab package is unpublished.

`just build` builds the libraries supported by the selected target; it does not
launch an application.

## Documentation website

You can check and serve the guides and crate pages in [`pages/`](pages/)
without a build. To run the interactive demos locally, install the
[WebAssembly prerequisites](apps/xgpui-ext-lab/extensions-web/README.md)
and build the demo bundles before starting the server.

```sh
just pages-check
just pages-demos  # Skip this step for a docs-only preview.
just pages-serve  # Open http://localhost:8000/
```

See [website deployment](docs/RELEASING.md#website-deployment) for publishing.

## Contributing

Contributions are welcome, including fully AI-generated code. You are responsible
for its quality. See [Contributing](CONTRIBUTING.md) for the short guide.

## License

[Apache License 2.0](LICENSE), consistent with GPUI from Zed.
Upstream copyright and license notices are preserved.
