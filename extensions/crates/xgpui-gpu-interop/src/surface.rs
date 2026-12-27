//! Platform-neutral surface: ring ownership, presentation and frame snapshots.
//! Slot memory, sync points and host preparation come from `crate::platform`.
use crate::platform::{self, SlotResources, SyncPoint};
use crate::ring::{Lease, Ring, Writing};
use crate::{AcquireError, SurfaceDesc, SurfaceStats, Transport};
use anyhow::{Result, ensure};
use gpui::{
    App, Bounds, Corners, CustomContent, CustomGeometry, DevicePixels, Pixels, Size, Window,
};
use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

struct Shared {
    desc: SurfaceDesc,
    ring: Ring,
    slots: Vec<Arc<SlotResources>>,
    /// Presented frames, oldest first. Every frame older than the newest
    /// ready one has been dropped; newer frames wait for their sync point.
    frames: Mutex<VecDeque<Arc<SurfaceFrame>>>,
    on_present: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    invalid: AtomicBool,
    feedback: Arc<Feedback>,
}

/// Compositor feedback for engines: how quickly presented frames are shown,
/// and how many are dropped unshown (rendered faster than composited).
#[derive(Default)]
struct Feedback {
    composited: std::sync::atomic::AtomicU64,
    unshown: std::sync::atomic::AtomicU64,
    /// Present-to-first-composition delay of the latest composited frame, µs.
    latency_us: std::sync::atomic::AtomicU64,
    /// Why a compositor could not use this surface, latched on the first
    /// `Unsupported` preparation failure; the surface then offers no frames.
    unsupported: Mutex<Option<String>>,
    /// Total presents; a present is resolved once composited or dropped unshown.
    presented: AtomicU64,
    /// Signalled whenever a present is resolved, for `wait_composited`.
    resolved: Condvar,
    resolved_lock: Mutex<()>,
    on_composited: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Refresh interval of the last window that painted the surface, ns (0: unknown).
    refresh_ns: AtomicU64,
}

impl Feedback {
    fn signal_resolved(&self) {
        let _guard = self.resolved_lock.lock().unwrap();
        self.resolved.notify_all();
    }
    fn all_resolved(&self, presents: u64) -> bool {
        self.composited.load(Ordering::Acquire) + self.unshown.load(Ordering::Acquire) >= presents
    }
}

/// A ring of shareable slots presented into xgpui (see the crate docs).
#[derive(Clone)]
pub struct EngineSurface(Arc<Shared>);

impl std::fmt::Debug for EngineSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineSurface")
            .field("desc", &self.0.desc)
            .field("stats", &self.stats())
            .finish()
    }
}

/// A slot acquired for writing. Drop it to give the slot back unpublished.
pub struct SurfaceSlot {
    writing: Writing,
    pub(crate) resources: Arc<SlotResources>,
    desc: SurfaceDesc,
}

impl SurfaceSlot {
    /// Ring index, stable for the surface's lifetime (useful as a cache key).
    pub fn index(&self) -> usize {
        self.writing.index()
    }
    pub fn desc(&self) -> SurfaceDesc {
        self.desc
    }
}

impl EngineSurface {
    #[cfg(target_os = "linux")]
    pub(crate) fn owns(&self, slot: &SurfaceSlot) -> bool {
        self.0.ring.owns(&slot.writing)
    }

    pub(crate) fn from_slots(desc: SurfaceDesc, slots: Vec<Arc<SlotResources>>) -> Result<Self> {
        desc.validate()?;
        ensure!(slots.len() == desc.slots, "slot count mismatch");
        Ok(Self(Arc::new(Shared {
            desc,
            ring: Ring::new(desc.slots),
            slots,
            frames: Mutex::new(VecDeque::new()),
            on_present: Mutex::new(None),
            invalid: AtomicBool::new(false),
            feedback: Arc::new(Feedback::default()),
        })))
    }

    pub fn desc(&self) -> SurfaceDesc {
        self.0.desc
    }

    pub fn transport(&self) -> Transport {
        Transport::ZeroCopy
    }

    /// A writable slot, or `WouldBlock` when every slot is in use.
    ///
    /// When the ring is full, first lets the compositor retire frames whose GPU
    /// sampling already finished (no later frame needs to be drawn, #197 K4).
    pub fn acquire(&self) -> Result<SurfaceSlot, AcquireError> {
        if !self.is_valid() {
            return Err(AcquireError::Invalidated);
        }
        let writing = match self.0.ring.acquire(false) {
            Some(writing) => writing,
            None => {
                // No locks are held here: retiring frames frees slots.
                platform::retire_completed(&self.0.slots);
                self.0.ring.acquire(true).ok_or(AcquireError::WouldBlock)?
            }
        };
        let resources = self.0.slots[writing.index()].clone();
        Ok(SurfaceSlot {
            writing,
            resources,
            desc: self.0.desc,
        })
    }

    /// Publish `slot` as the latest frame, readable once `sync` is reached.
    ///
    /// Frames whose sync point is known to be submitted (every frame from a
    /// `WgpuSurfaceTarget`, and `unsafe` submitted points on macOS) are shown
    /// at once, with a GPU-side wait. Any other frame is shown only once its
    /// sync point is observed reached; until then the last ready frame stays
    /// on screen, so an engine that never signals cannot stall composition.
    pub fn present(&self, slot: SurfaceSlot, sync: SyncPoint) -> Result<()> {
        ensure!(self.is_valid(), AcquireError::Invalidated);
        ensure!(
            self.0.ring.owns(&slot.writing),
            "slot belongs to another surface"
        );
        self.0.feedback.presented.fetch_add(1, Ordering::AcqRel);
        let lease = self.0.ring.publish(slot.writing);
        let frame = Arc::new(SurfaceFrame {
            desc: self.0.desc,
            resources: slot.resources,
            sync,
            _lease: lease,
            presented_at: Instant::now(),
            composited: AtomicBool::new(false),
            feedback: self.0.feedback.clone(),
        });
        let ready = frame.sync.ready();
        let waiter = (!ready).then(|| Arc::downgrade(&frame));
        let superseded = {
            let mut frames = self.0.frames.lock().unwrap();
            let superseded = if ready {
                frames.drain(..).collect()
            } else {
                Vec::new()
            };
            frames.push_back(frame);
            superseded
        };
        // Drop superseded frames outside the lock: their leases free slots.
        drop(superseded);
        if let Some(frame) = waiter {
            spawn_waiter(Arc::downgrade(&self.0), frame);
        }
        notify(&self.0);
        Ok(())
    }

    /// Immutable snapshot of the latest presented frame, for scene placement
    /// in a window whose effective color mode is wide-gamut SDR. Use [`Self::preview_content`] for other windows, or
    /// [`Self::paint`], which chooses for the window.
    pub fn content(&self) -> Option<Arc<dyn CustomContent>> {
        self.content_for(true)
    }

    /// Like [`Self::content`], for a window that is not wide-gamut: RGBA16F
    /// slots are composited as an sRGB preview. BGRA8 slots composite the same either way.
    pub fn preview_content(&self) -> Option<Arc<dyn CustomContent>> {
        self.content_for(false)
    }

    /// Why the compositor could not use this surface (for example, the
    /// engine and compositor are on different GPUs), once a preparation has
    /// failed with [`Unsupported`](crate::Unsupported). The surface then
    /// offers no frames, so it costs at most one failed composition.
    pub fn unsupported(&self) -> Option<crate::Unsupported> {
        self.0
            .feedback
            .unsupported
            .lock()
            .unwrap()
            .clone()
            .map(crate::Unsupported)
    }

    fn content_for(&self, wide: bool) -> Option<Arc<dyn CustomContent>> {
        if self.0.feedback.unsupported.lock().unwrap().is_some() {
            return None;
        }
        let (frame, superseded) = {
            let mut frames = self.0.frames.lock().unwrap();
            let newest_ready = frames.iter().rposition(|frame| frame.sync.ready())?;
            let superseded: Vec<_> = frames.drain(..newest_ready).collect();
            (frames[0].clone(), superseded)
        };
        drop(superseded);
        Some(Arc::new(FrameView { frame, wide }))
    }

    /// Paint the latest frame into `bounds`, scaled from the slot size.
    /// The host clips the frame to the rounded shape, so it matches rounded
    /// containers (GPUI's `overflow_hidden` clips to a rectangle only).
    ///
    /// Also records the window's refresh interval for the engine
    /// ([`Self::refresh_interval`], used by `Presentation::Auto`).
    pub fn paint(
        &self,
        window: &mut Window,
        cx: &App,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
    ) {
        if let Some(refresh) = window.refresh_interval(cx) {
            let ns = u64::try_from(refresh.as_nanos()).unwrap_or(u64::MAX);
            self.0.feedback.refresh_ns.store(ns, Ordering::Relaxed);
        }
        let wide = window.color_status().is_presenting_wide_gamut_sdr();
        if let Some(content) = self.content_for(wide) {
            window.paint_custom(
                CustomGeometry::RoundedRect {
                    bounds,
                    corner_radii,
                },
                content,
            );
        }
    }

    /// Called after every present, on the presenting thread, and when a frame
    /// that was waiting for its sync point becomes ready, on a waiter thread.
    /// Typically wakes the UI to redraw.
    pub fn on_present(&self, callback: impl Fn() + Send + Sync + 'static) {
        *self.0.on_present.lock().unwrap() = Some(Arc::new(callback));
    }

    /// Block until every frame presented so far has been composited, or
    /// dropped unshown because a newer one replaced it, or until `timeout`
    /// passes. Returns `false` on timeout (for example while the window is
    /// hidden or minimized) and after [`Self::invalidate`].
    ///
    /// The recommended pacing for an animating engine: present, wait here,
    /// then render the next frame. Each frame is then shown exactly once, at
    /// the display's rate; an engine on a timer of its own drifts against
    /// vsync and drops frames, which shows as jumps.
    pub fn wait_composited(&self, timeout: Duration) -> bool {
        let feedback = &self.0.feedback;
        let presents = feedback.presented.load(Ordering::Acquire);
        let deadline = Instant::now() + timeout;
        let mut guard = feedback.resolved_lock.lock().unwrap();
        loop {
            if feedback.all_resolved(presents) {
                return true;
            }
            let now = Instant::now();
            if !self.is_valid() || now >= deadline {
                return false;
            }
            guard = feedback
                .resolved
                .wait_timeout(guard, deadline - now)
                .unwrap()
                .0;
        }
    }

    /// Called once per presented frame, the first time a window composites
    /// it, on the compositing (UI) thread. Keep it short: for example, wake
    /// an engine that steps once per shown frame.
    pub fn on_composited(&self, callback: impl Fn() + Send + Sync + 'static) {
        *self.0.feedback.on_composited.lock().unwrap() = Some(Arc::new(callback));
    }

    /// Refresh interval of the display showing the window that last painted
    /// this surface (recorded by [`Self::paint`]); `None` before the first
    /// paint or when the display doesn't report one. Engines can use it as a
    /// time step; `Presentation::Auto` uses it to choose a mode.
    pub fn refresh_interval(&self) -> Option<Duration> {
        match self.0.feedback.refresh_ns.load(Ordering::Relaxed) {
            0 => None,
            ns => Some(Duration::from_nanos(ns)),
        }
    }

    pub fn stats(&self) -> SurfaceStats {
        let mut stats = self.0.ring.stats();
        stats.waiting = self
            .0
            .frames
            .lock()
            .unwrap()
            .iter()
            .filter(|frame| !frame.sync.ready())
            .count();
        let feedback = &self.0.feedback;
        stats.composited = feedback.composited.load(Ordering::Relaxed);
        stats.unshown = feedback.unshown.load(Ordering::Relaxed);
        stats.composite_latency_ms = feedback.latency_us.load(Ordering::Relaxed) as f32 / 1000.;
        stats
    }

    /// Mark the surface unusable, typically from the engine's device-lost
    /// callback (#197 K6). Later `acquire`/`present` calls fail with
    /// `AcquireError::Invalidated`. The last presented frame keeps displaying:
    /// the compositor holds its own reference to that frame's shared memory,
    /// so it outlives the engine device. Recover by creating a new engine
    /// device and surface.
    ///
    /// On Windows this also releases every engine D3D12 object the surface
    /// holds. D3D12 devices are singletons per adapter, so a replacement device
    /// on the same adapter can only be created once nothing holds the lost one:
    /// drop your own device, queue and resources (and the surface target)
    /// before creating the replacement.
    pub fn invalidate(&self) {
        self.0.invalid.store(true, Ordering::Release);
        for slot in &self.0.slots {
            slot.release_engine();
        }
        self.0.feedback.signal_resolved();
    }

    /// `false` after `invalidate`.
    pub fn is_valid(&self) -> bool {
        !self.0.invalid.load(Ordering::Acquire)
    }
}

fn notify(shared: &Shared) {
    let callback = shared.on_present.lock().unwrap().clone();
    if let Some(callback) = callback {
        callback();
    }
}

/// Wait off the UI thread for a frame's sync point, then wake the UI. Exits
/// early when the frame is superseded or the surface is dropped; a sync point
/// that is never reached keeps only this thread waiting, in short slices.
fn spawn_waiter(shared: Weak<Shared>, frame: Weak<SurfaceFrame>) {
    let _ = std::thread::Builder::new()
        .name("gpu-interop-wait".into())
        .spawn(move || {
            loop {
                let Some(waiting) = frame.upgrade() else {
                    return;
                };
                let reached = waiting.sync.wait_reached(Duration::from_millis(100));
                drop(waiting);
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                if reached {
                    notify(&shared);
                    return;
                }
            }
        });
}

/// One presented frame. Holding it keeps its slot published.
struct SurfaceFrame {
    desc: SurfaceDesc,
    resources: Arc<SlotResources>,
    sync: SyncPoint,
    _lease: Arc<Lease>,
    presented_at: Instant,
    composited: AtomicBool,
    feedback: Arc<Feedback>,
}
impl SurfaceFrame {
    /// Record the first composition of this frame.
    fn note_composited(&self) {
        if !self.composited.swap(true, Ordering::AcqRel) {
            let feedback = &self.feedback;
            feedback.composited.fetch_add(1, Ordering::Relaxed);
            feedback.latency_us.store(
                self.presented_at.elapsed().as_micros() as u64,
                Ordering::Relaxed,
            );
            feedback.signal_resolved();
            let callback = feedback.on_composited.lock().unwrap().clone();
            if let Some(callback) = callback {
                callback();
            }
        }
    }
}
impl Drop for SurfaceFrame {
    fn drop(&mut self) {
        if !self.composited.load(Ordering::Acquire) {
            self.feedback.unshown.fetch_add(1, Ordering::Relaxed);
            self.feedback.signal_resolved();
        }
    }
}
impl std::fmt::Debug for SurfaceFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceFrame")
            .field("desc", &self.desc)
            .field("sync", &self.sync)
            .finish()
    }
}

/// A frame placed for a wide or non-wide window. Holding it keeps the
/// frame's slot published.
#[derive(Debug)]
struct FrameView {
    frame: Arc<SurfaceFrame>,
    wide: bool,
}

impl CustomContent for FrameView {
    fn image_source_size(&self) -> Option<Size<DevicePixels>> {
        Some(self.frame.desc.extent())
    }
    fn image_color_mode(&self) -> gpui::ImageColorMode {
        self.frame.desc.format.color_mode(self.wide)
    }
    fn prepare(&self, backend: &dyn Any, _: Size<DevicePixels>) -> Result<Box<dyn Any>> {
        let frame = &self.frame;
        let prepared = platform::prepare_frame(
            &frame.desc,
            &frame.resources,
            &frame.sync,
            self.image_color_mode(),
            backend,
        );
        match &prepared {
            Ok(_) => frame.note_composited(),
            Err(error) => {
                if let Some(reason) = error.downcast_ref::<crate::Unsupported>() {
                    let mut latched = frame.feedback.unsupported.lock().unwrap();
                    latched.get_or_insert_with(|| reason.0.clone());
                }
            }
        }
        prepared
    }
}
