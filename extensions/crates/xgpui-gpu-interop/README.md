# xgpui-gpu-interop

Zero-copy GPU interop for [xgpui](https://xgpui.dev/): show frames from a GPU engine you own in xgpui windows, the way an engine presents to a swapchain. The engine keeps its own device, queue and thread, and renders or runs compute shaders as it likes; xgpui composites the result with no copies.

Use it when GPUI paints are not enough: long compute passes, image pipelines, simulations or anything that should not run inside GPUI's frame.

0.1 is the first release; the API may change. Guide: [GPU interop](https://xgpui.dev/gpu-interop.html).

## Use it

```sh
cargo add xgpui-gpu-interop --features wgpu
```

The central type is `EngineSurface`: a small ring of textures (*slots*) shared between the engine's GPU device and xgpui's compositor. The engine acquires a slot, renders into it and presents it; xgpui shows the newest presented slot wherever the surface is painted.

```rust,ignore
let mut target = WgpuSurfaceTarget::new(SurfaceDesc {
    width: 640,
    height: 400,
    format: SurfaceFormat::Rgba16FloatLinearP3, // or Bgra8Srgb
    slots: 3,
}, &device, &queue)?;
let slot = target.surface().acquire()?;       // Err(WouldBlock) when the ring is full
let texture = target.texture(&slot)?;         // render, or compute into it (RGBA16F)
target.present(slot, [encoder.finish()])?;    // submits, then publishes the frame
target.surface().paint(window, cx, bounds, radii); // in an element's paint phase
```

## Platforms

| Platform | Slots | Synchronisation | Copies |
| --- | --- | --- | --- |
| macOS (Metal) | IOSurface | `MTLSharedEvent` | none |
| Linux (Vulkan) | opaque-fd external memory | exported timeline semaphore | none |
| Windows (D3D12 engine, D3D11 compositor) | shared NT-handle textures | shared fence | none |

Engines today: on Linux and Windows an engine uses wgpu, through feature `wgpu` and `WgpuSurfaceTarget`. Create its device with `WgpuSurfaceTarget::request_device`, or `request_device_with_limits` for more than wgpu's default limits; both work on every platform (on Linux they also enable GPU-side handoff and a low-priority queue). On macOS a raw Metal engine can also present directly, using `SyncPoint::new` or the `unsafe SyncPoint::submitted`. On Linux, the same feature enables `VulkanSurfaceTarget` for engines using ash directly. The compositor still uses wgpu.

Create the target with the engine’s Vulkan instance, physical device and logical device on the compositor GPU. Enable `VK_KHR_external_memory_fd`. Acquire a slot from `surface()`, get its borrowed `image(&slot)` and overwrite the full image. Transition to `SHADER_READ_ONLY_OPTIMAL`, then release to `QUEUE_FAMILY_EXTERNAL` with that layout unchanged. Wait for the producer fence before calling `present_completed(slot)`. Keep the device alive through target destruction. The wgpu producer retains its asynchronous timeline path.

## Guarantees
- **Slots are immutable once published.** A presented slot is never rewritten while a retained scene or in-flight composition uses it. It returns to the ring afterwards, even if no further frames are drawn. Size the ring at 3 plus one for each additional window showing the surface: a window that isn't drawing, such as a minimized one, keeps its last frame in its retained scene, and that pins the slot until it draws again.
- **Colour.** `Bgra8Srgb` works in every window. `Rgba16FloatLinearP3` is shown in wide gamut in a `WideGamutSdr` window and as a mapped sRGB preview elsewhere: `paint` chooses for each window, and `preview_content` / `content` choose explicitly. RGBA16F slots allow storage writes. Colour is verified against a CPU reference on all three platforms.
- **A misbehaving engine can't stall composition.** The compositor waits on the GPU only for frames whose signal is known to be submitted. Every `WgpuSurfaceTarget` frame qualifies, and so does a macOS frame presented with the `unsafe SyncPoint::submitted`. Any other frame is shown only once its signal has been seen reached, and until then the last ready frame stays on screen. Not covered: submitted work that never finishes (a GPU hang), which ends with the driver's timeout and device-loss handling.
- **Unsupported compositors.** A compositor that can't use the surface, for example because the engine is on a different GPU, fails the first preparation with `Unsupported`. The surface latches that reason, reported by `EngineSurface::unsupported()`, and offers no further frames. See [Errors](#errors).
- **Recovery.** `EngineSurface::invalidate()` on engine device loss: the last frame keeps showing, and a new surface on a new device recovers. Replacement of the compositor's own device re-imports slots. On Windows, D3D12 devices are singletons per adapter, so drop every object of the lost device (device, queue, resources, `WgpuSurfaceTarget`) before creating the replacement; `invalidate()` releases the surface's own D3D12 objects.

## Errors

Problems surface in two places, so check both:

- **Creation.** `WgpuSurfaceTarget::new` returns an error immediately for an invalid `SurfaceDesc` (each side 1–16384 px, 2–8 slots, at most 512 MiB per ring), or for a device on the wrong wgpu backend (for example, not D3D12 on Windows). Nothing has been shown yet.
- **First composition.** Whether the *compositor* can import the slots is known only when a window first composites the surface. If it can't, that preparation fails with `Unsupported`, and `EngineSurface::unsupported()` returns `Some` from then on. It returns `None` before the first composition and whenever composition succeeded. Once set it never clears. `acquire` and `present` still succeed, but no frame is shown, so stop rendering and report `reason()`. A new surface does not help; it needs a different engine device.

`acquire` reports ring state separately: `AcquireError::WouldBlock` (retry after the next frame) and `AcquireError::Invalidated` (after `invalidate()`; create a new surface).

## Resizing

A surface's size is fixed at creation. To follow a resizable view:

1. Keep painting the current surface. `paint` scales the slot to `bounds`, so the last frame stretches to the new size meanwhile.
2. Debounce size changes, for example by about 100 ms after the last change, so a window drag doesn't create a surface per frame.
3. Then create a new `WgpuSurfaceTarget` at the new physical size (`bounds` × the window's scale factor) on the same device, render its first frame, hand the new `EngineSurface` to the view, and drop the old target.

Each surface holds its own ring of slots, so budget memory for both while they overlap.

## Device limits

`WgpuSurfaceTarget::request_device` requests wgpu's default limits: 2D textures up to 8192 px a side and storage buffer bindings up to 128 MiB. A `SurfaceDesc` may be up to 16384 px a side, but the engine can render into a slot only within its device's `max_texture_dimension_2d`. For large images, or engines with large buffers, use `request_device_with_limits`:

```rust,ignore
let (device, queue) = WgpuSurfaceTarget::request_device_with_limits(&adapter, adapter.limits())?;
```

Pass `adapter.limits()` for everything the GPU offers, or raise only the limits you need. It keeps the platform setup of `request_device`, so prefer it to calling `adapter.request_device` yourself.

## Pacing and presentation

**Step once per composited frame.** For an animating engine, present a frame, wait until the window has shown it, then render the next one:

```rust,ignore
target.set_presentation(Presentation::Auto); // GPU wait or observe-only, per frame
loop {
    let slot = target.surface().acquire()?;
    render_into(target.texture(&slot)?)?;
    target.present(slot, [encoder.finish()])?;
    target.surface().wait_composited(Duration::from_millis(100)); // false while hidden
}
```

Each frame is then shown exactly once, at the display's rate, so motion is even. An engine on a timer of its own drifts against vsync and drops frames, which shows as jumps: `interop-boids` lost 4–5% of its frames that way (13% while resizing), and none paced like this. Prefer this to redrawing from `on_present`, which suits engines that render on demand. `on_composited` is the callback form, run on the UI thread.

**Presentation.** `set_presentation` chooses how the compositor treats frames:
- **`GpuWait`** (the default): the compositor waits on the GPU, so the next UI frame shows each frame. Best while a frame's GPU work fits in a display frame.
- **`ObserveOnly`**: frames are shown once complete, so slow work never holds up the UI.
- **`Auto`**: switches between the two from the measured GPU time (`step_gpu_ms()`): observe-only above one refresh interval, GPU waits again below ¾ of one. In `interop-boids`, GPU waits held a 54 ms step's UI to 18 fps while resizing, and observe-only cost 9 ms steps a second UI frame (60 → 38 steps/s); `Auto` avoids both.

`presentation()` reports the mode in effect. `set_gpu_wait(bool)` is shorthand for `GpuWait` / `ObserveOnly`.

**Refresh interval.** `paint(window, cx, …)` records the window's refresh interval, which `Auto` uses and engines can read with `EngineSurface::refresh_interval()`, for example as a time step. It follows the window to another display.

## Feedback and heavy engines

`SurfaceStats` reports `composited`, `unshown` (frames dropped before they were ever shown) and `composite_latency_ms` (the time from `present` to first composition).

An engine whose frames cost a lot of GPU time should turn on **heavy-engine mode**:

```rust,ignore
target.set_heavy(Some(HeavyEngine::default())); // observe-only + pacing + chunk advice
loop {
    let chunks = target.suggested_chunks();     // submit all but the last with the queue
    render_frame_in(chunks, &mut target)?;      // the last chunk goes with present()
    std::thread::sleep(target.pace());          // backs off while the UI lags
}
```

Heavy-engine mode combines three measures, because the stress tests showed that each alone falls short:

1. **Observe-only presentation** (`set_gpu_wait(false)`). The compositor never waits for an unfinished engine frame.
2. **Short submissions** of about `chunk_ms` of GPU time, so the GPU can schedule the compositor between them. At most `max_chunks` per frame (default 64).
3. **Throttling on compositor lag.**

On Linux the engine queue is also created at low priority where the driver supports it. The Windows D3D12 queue priority cannot be lowered through wgpu.

Measured with 4 × 4K engines at a GPU-saturating load on an Intel Iris Xe: the UI went from 5–6 frames in 6 s with the defaults to p50 16.7 ms, with a p95 of 20.5 ms on Windows and 33.6 ms on Linux. On an Apple M-series running 8 × 4K at a heavier load, it went from starved to p50 16.7 ms and p95 51 ms.

## Known limits

- **Tested hardware:** Apple M-series; Intel Iris Xe (Fedora 44 and Windows 11); Intel Arc 140T (Windows 11); AMD Radeon 780M (Linux). NVIDIA GPUs are untested.
- **One GPU at a time.** The engine must run on the compositor's GPU; on a machine with two GPUs an engine on the other one is refused with `Unsupported`. Helping engines pick the compositor's GPU is not planned; contributions are welcome ([#253](https://github.com/gpui-luma-dev/xgpui/issues/253)). Creating the surface succeeds; the refusal comes at the first composition, as [`unsupported()`](#errors). The reason names the cause where the platform can tell: on Windows, `engine and compositor use different GPUs (engine adapter …, compositor adapter …)` with both adapter LUIDs; on Linux, `the compositor cannot import the engine's memory (different GPU or driver?)`.
- **Colour.** Linux wide SDR requires a Wayland window with negotiated P3 output. Other windows use the sRGB preview.
- **Engines:** wgpu on all three platforms, raw Metal on macOS and raw Vulkan on Linux. Raw D3D12 remains unsupported.

## Examples

From the [xgpui repository](https://github.com/gpui-luma-dev/xgpui):

- `cargo run --release -p xgpui-ext-lab --bin interop-boids`: wgpu's boids example (compute feeding render, on persistent GPU buffers) as an engine in an xgpui window.
- `cargo run -p xgpui-ext-lab --bin gpu-canvas-workbench`: the example application, with `--check` for automated verification.
- `cargo run -p xgpui-ext-lab --bin gpu-interop-lab -- --threaded`. Stress testing: `--stress-surfaces N --stress-size WxH --work N [--heavy]`.

Design: [#197](https://github.com/gpui-luma-dev/xgpui/issues/197). Transport evidence: [#198](https://github.com/gpui-luma-dev/xgpui/issues/198). Device-loss runs, including a real Windows GPU reset: [#119](https://github.com/gpui-luma-dev/xgpui/issues/119).

## GPUI public API changes: additions and compatibility

Seven additive hooks in `gpui-wgpu`, `gpui-windows` and `gpui-apple` let this extension adopt shared textures and wait on engine signals. They ship in `xgpui-wgpu` 2.3.0, `xgpui-windows` 2.2.0 and `xgpui-apple` 4.1.0. Nothing in `gpui` changes and no application needs to migrate. See [the backend hooks](https://xgpui.dev/gpui-public-api.html#gpu-interop-197).
