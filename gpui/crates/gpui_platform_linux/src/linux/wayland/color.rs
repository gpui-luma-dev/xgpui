//! Negotiate one immutable SDR description per display connection. A compositor
//! accepting P3 content does not imply that every attached panel covers P3.
use super::WaylandClientStatePtr;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop, globals::GlobalList,
    protocol::wl_surface::WlSurface,
};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_v1::WpColorManagementSurfaceV1,
    wp_color_manager_v1::{self as manager, WpColorManagerV1},
    wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1,
    wp_image_description_v1::{self as image, WpImageDescriptionV1},
};

#[derive(Default)]
struct Capabilities {
    parametric: bool,
    p3: bool,
    gamma22: bool,
    srgb: bool,
    perceptual: bool,
    ready: bool,
}

impl Capabilities {
    fn supports_p3(&self) -> bool {
        self.parametric && self.p3 && (self.gamma22 || self.srgb) && self.perceptual
    }
}
impl Dispatch<WpColorManagerV1, ()> for Capabilities {
    fn event(
        state: &mut Self,
        _: &WpColorManagerV1,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use manager::Event::*;
        match event {
            SupportedFeature {
                feature: WEnum::Value(manager::Feature::Parametric),
            } => state.parametric = true,
            SupportedPrimariesNamed {
                primaries: WEnum::Value(manager::Primaries::DisplayP3),
            } => state.p3 = true,
            SupportedTfNamed {
                tf: WEnum::Value(manager::TransferFunction::Gamma22),
            } => state.gamma22 = true,
            SupportedTfNamed {
                tf: WEnum::Value(manager::TransferFunction::Srgb),
            } => state.srgb = true,
            SupportedIntent {
                render_intent: WEnum::Value(manager::RenderIntent::Perceptual),
            } => state.perceptual = true,
            _ => {}
        }
    }
}
delegate_noop!(Capabilities: ignore WpImageDescriptionCreatorParamsV1);
delegate_noop!(WaylandClientStatePtr: ignore WpColorManagementSurfaceV1);

impl Dispatch<WpImageDescriptionV1, ()> for Capabilities {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionV1,
        event: image::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            image::Event::Ready { .. } => state.ready = true,
            image::Event::Failed { msg, .. } => log::warn!("Wayland rejected SDR P3: {msg}"),
            _ => {}
        }
    }
}

pub(super) struct ColorManager {
    outputs: RefCell<gpui_util::collections::FxHashMap<ObjectId, OutputColor>>,
    manager: WpColorManagerV1,
    description: Option<WpImageDescriptionV1>,
}

impl ColorManager {
    pub(super) fn bind(globals: &GlobalList, conn: &Connection) -> Option<Self> {
        // Use a private queue at startup so negotiation never re-enters application callbacks.
        let mut queue = conn.new_event_queue::<Capabilities>();
        let qh = queue.handle();
        let manager: WpColorManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
        let mut caps = Capabilities::default();
        if queue.roundtrip(&mut caps).is_err() || !caps.supports_p3() {
            manager.destroy();
            return None;
        }
        // Mesa WSI can claim wp_color_management_surface_v1 as soon as
        // sRGB is advertised. A second get_surface is a fatal protocol error.
        // Use only the swapchain color space in that case.
        if caps.srgb {
            return Some(Self {
                manager,
                description: None,
                outputs: Default::default(),
            });
        }
        let creator = manager.create_parametric_creator(&qh, ());
        creator.set_primaries_named(manager::Primaries::DisplayP3);
        creator.set_tf_named(manager::TransferFunction::Gamma22);
        let description = creator.create(&qh, ());
        let color = Self {
            manager,
            description: Some(description),
            outputs: Default::default(),
        };
        queue.roundtrip(&mut caps).ok()?;
        caps.ready.then_some(color)
    }

    pub(super) fn surface(
        &self,
        surface: &WlSurface,
        qh: &QueueHandle<WaylandClientStatePtr>,
        renderer: &gpui_wgpu::WgpuRenderer,
    ) -> Option<ColorSurface> {
        let tag = if renderer.supports_display_p3() {
            None
        } else {
            let description = self.description.as_ref()?;
            if !renderer.supports_p3_gamma22() {
                return None;
            }
            Some(SurfaceTag {
                surface: self.manager.get_surface(surface, qh, ()),
                description: description.clone(),
                presented_wide: false,
            })
        };
        Some(ColorSurface { tag })
    }
}
impl Drop for ColorManager {
    fn drop(&mut self) {
        if let Some(description) = &self.description {
            description.destroy();
        }
        self.manager.destroy();
    }
}

// Keep the accepted intent across recovery. A new WSI surface can expose
// different formats, even though the wl_surface and output profile survived.
pub(super) fn status(
    requested: bool,
    available: bool,
    display: Option<bool>,
) -> gpui::WindowColorStatus {
    use gpui::WindowColorMode::{Default, WideGamutSdr};
    gpui::WindowColorStatus::new(
        if requested { WideGamutSdr } else { Default },
        if requested && available {
            WideGamutSdr
        } else {
            Default
        },
        available,
        display,
        (requested && !available).then_some(gpui::WindowColorFallback::PlatformPolicy),
    )
}

pub(super) struct ColorSurface {
    tag: Option<SurfaceTag>,
}

struct SurfaceTag {
    surface: WpColorManagementSurfaceV1,
    description: WpImageDescriptionV1,
    presented_wide: bool,
}
impl ColorSurface {
    pub(super) fn before_present(&mut self, wide: bool) {
        let Some(tag) = &mut self.tag else {
            return;
        };
        if wide == tag.presented_wide {
            return;
        }
        if wide {
            tag.surface
                .set_image_description(&tag.description, manager::RenderIntent::Perceptual);
        } else {
            tag.surface.unset_image_description();
        }
        tag.presented_wide = wide;
    }
}
impl Drop for SurfaceTag {
    fn drop(&mut self) {
        self.surface.destroy();
    }
}

// Track the output independently of the surface encoding. An HDR container
// may use BT.2020 even when its actual target primaries are much narrower.
use std::{
    cell::RefCell,
    sync::{Arc, OnceLock},
};
use wayland_backend::client::ObjectId;
use wayland_client::{Proxy, protocol::wl_output::WlOutput};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_output_v1::{self as output, WpColorManagementOutputV1},
    wp_image_description_info_v1::{self as info, WpImageDescriptionInfoV1},
};

#[derive(Default)]
pub(super) struct Gamut {
    source: OnceLock<bool>,
    target: OnceLock<bool>,
}

struct OutputColor {
    output: WpColorManagementOutputV1,
    profile: OutputProfile,
}

// Keep the last complete profile while a replacement is in flight. Source
// primaries can arrive before narrower target primaries in a later dispatch.
#[derive(Default)]
struct OutputProfile {
    pending: Arc<Gamut>,
    wide: Option<bool>,
}

impl OutputProfile {
    fn refresh(&mut self) -> Arc<Gamut> {
        self.pending = Arc::default();
        self.pending.clone()
    }

    fn finish(&mut self, reply: &Arc<Gamut>) -> bool {
        if !Arc::ptr_eq(&self.pending, reply) {
            return false;
        }
        let wide = reply.target.get().or_else(|| reply.source.get()).copied();
        std::mem::replace(&mut self.wide, wide) != wide
    }
}
impl Drop for OutputColor {
    fn drop(&mut self) {
        self.output.destroy();
    }
}

impl ColorManager {
    pub(super) fn watch(&self, output: &WlOutput, qh: &QueueHandle<WaylandClientStatePtr>) {
        let object = self.manager.get_output(output, qh, output.id());
        let profile = OutputProfile::default();
        object.get_image_description(qh, profile.pending.clone());
        self.outputs.borrow_mut().insert(
            output.id(),
            OutputColor {
                output: object,
                profile,
            },
        );
    }
    pub(super) fn remove(&self, id: &ObjectId) {
        self.outputs.borrow_mut().remove(id);
    }
    pub(super) fn wide(&self, id: &ObjectId) -> Option<bool> {
        self.outputs.borrow().get(id)?.profile.wide
    }

    pub(super) fn finish_profile(&self, reply: &Arc<Gamut>) -> Option<ObjectId> {
        self.outputs
            .borrow_mut()
            .iter_mut()
            .find_map(|(id, entry)| entry.profile.finish(reply).then(|| id.clone()))
    }
}

impl Dispatch<WpColorManagementOutputV1, ObjectId> for WaylandClientStatePtr {
    fn event(
        this: &mut Self,
        output: &WpColorManagementOutputV1,
        event: output::Event,
        id: &ObjectId,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let output::Event::ImageDescriptionChanged = event
            && let Some(manager) = &this.get_client().borrow().globals.color
            && let Some(entry) = manager.outputs.borrow_mut().get_mut(id)
        {
            // Each immutable description owns its result so stale replies
            // cannot overwrite a newer profile after an output change.
            output.get_image_description(qh, entry.profile.refresh());
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Arc<Gamut>> for WaylandClientStatePtr {
    fn event(
        this: &mut Self,
        description: &WpImageDescriptionV1,
        event: image::Event,
        gamut: &Arc<Gamut>,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let image::Event::Ready { .. } = event {
            description.get_information(qh, gamut.clone());
        } else if let image::Event::Failed { .. } = event {
            this.finish_output_profile(gamut);
        }
        description.destroy();
    }
}

// Compare CIE xy triangle areas in the protocol's millionths. Allow 5%
// headroom above sRGB to ignore small EDID rounding and calibration shifts.
fn wider_than_srgb([rx, ry, gx, gy, bx, by]: [i32; 6]) -> bool {
    let [rx, ry, gx, gy, bx, by] = [rx, ry, gx, gy, bx, by].map(f64::from);
    let twice_area = ((rx - bx) * (gy - by) - (ry - by) * (gx - bx)).abs();
    twice_area > 224_100_000_000. * 1.05
}

impl Dispatch<WpImageDescriptionInfoV1, Arc<Gamut>> for WaylandClientStatePtr {
    fn event(
        this: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: info::Event,
        gamut: &Arc<Gamut>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            info::Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                ..
            } => {
                gamut
                    .source
                    .get_or_init(|| wider_than_srgb([r_x, r_y, g_x, g_y, b_x, b_y]));
            }
            info::Event::TargetPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                ..
            } => {
                gamut
                    .target
                    .get_or_init(|| wider_than_srgb([r_x, r_y, g_x, g_y, b_x, b_y]));
            }
            info::Event::Done => this.finish_output_profile(gamut),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_primaries_distinguish_srgb_and_p3() {
        assert!(!wider_than_srgb([
            640000, 330000, 300000, 600000, 150000, 60000
        ]));
        assert!(wider_than_srgb([
            677734, 313477, 255859, 693359, 146484, 52734
        ]));
    }

    #[test]
    fn wide_intent_survives_output_and_device_changes() {
        use gpui::WindowColorMode::{Default, WideGamutSdr};
        for (available, display, effective, present) in [
            (true, Some(true), WideGamutSdr, true),
            (true, Some(false), WideGamutSdr, false),
            (false, Some(true), Default, false),
            (true, None, WideGamutSdr, true),
        ] {
            let report = status(true, available, display);
            assert_eq!(report.requested(), WideGamutSdr);
            assert_eq!(report.effective(), effective);
            assert_eq!(report.is_presenting_wide_gamut_sdr(), present);
            assert_eq!(report.fallback().is_some(), !available);
            assert_eq!(status(false, available, display).effective(), Default);
        }
    }

    #[test]
    fn profile_updates_are_atomic_and_ignore_stale_replies() {
        let mut profile = OutputProfile::default();
        let first = profile.pending.clone();
        first.source.set(true).unwrap();
        assert!(profile.finish(&first));
        assert_eq!(profile.wide, Some(true));

        let stale = profile.refresh();
        let narrow = profile.refresh();
        narrow.source.set(true).unwrap();
        narrow.target.set(false).unwrap();
        assert_eq!(profile.wide, Some(true));
        assert!(profile.finish(&narrow));
        assert_eq!(profile.wide, Some(false));
        stale.source.set(true).unwrap();
        assert!(!profile.finish(&stale));
        assert_eq!(profile.wide, Some(false));

        let wide = profile.refresh();
        wide.source.set(true).unwrap();
        assert!(profile.finish(&wide));
        assert_eq!(profile.wide, Some(true));
        let unavailable = profile.refresh();
        assert!(profile.finish(&unavailable));
        assert_eq!(profile.wide, None);
    }

    #[test]
    fn require_every_advertised_component() {
        for mask in 0..16 {
            let caps = Capabilities {
                parametric: mask & 1 != 0,
                p3: mask & 2 != 0,
                gamma22: mask & 4 != 0,
                srgb: false,
                perceptual: mask & 8 != 0,
                ready: false,
            };
            assert_eq!(caps.supports_p3(), mask == 15);
            let native = Capabilities {
                srgb: true,
                gamma22: false,
                ..caps
            };
            assert_eq!(native.supports_p3(), mask & 11 == 11);
        }
    }
}
