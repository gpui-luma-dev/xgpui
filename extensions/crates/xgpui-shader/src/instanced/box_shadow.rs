use super::*;
use gpui::{BoxShadow, Corners};
use std::sync::OnceLock;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct BoxInstance {
    receiver: [f32; 4],
    radii: [f32; 4],
    offset: [f32; 4],
    metrics: [f32; 4],
    color: [f32; 4],
}

impl ShaderInstance for BoxInstance {
    const FIELDS: &'static [InstanceField] = &[
        InstanceField {
            name: "receiver",
            offset: 0,
            components: 4,
        },
        InstanceField {
            name: "radii",
            offset: 16,
            components: 4,
        },
        InstanceField {
            name: "offset",
            offset: 32,
            components: 4,
        },
        InstanceField {
            name: "metrics",
            offset: 48,
            components: 4,
        },
        InstanceField {
            name: "color",
            offset: 64,
            components: 4,
        },
    ];
}

pub(crate) fn paint_box_shadow(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    r: Corners<Pixels>,
    smoothing: f32,
    shadow: &BoxShadow,
    opacity: f32,
) -> Result<()> {
    let blur = shadow.blur_radius.max(gpui::px(0.));
    let spread = shadow.spread_radius;
    let extent = if shadow.inset {
        bounds
    } else {
        let shape = (bounds + shadow.offset).dilate(spread);
        if shape.is_empty() {
            return Ok(());
        }
        shape.dilate(blur * 3.)
    };
    if extent.is_empty() || opacity <= 0. || shadow.color.a <= 0. {
        return Ok(());
    }
    static PROGRAM: OnceLock<ShaderProgram<BoxInstance>> = OnceLock::new();
    let program = PROGRAM.get_or_init(|| {
        ShaderProgram::new(concat!(
            include_str!("../corner.wgsl"),
            include_str!("box_shadow.wgsl")
        ))
        .expect("built-in box shadow program")
    });
    let color = shadow.color.to_rgb();
    let origin = bounds.origin - extent.origin;
    window.paint_custom_shader(
        extent,
        program,
        BoxInstance {
            receiver: [
                origin.x.into(),
                origin.y.into(),
                bounds.size.width.into(),
                bounds.size.height.into(),
            ],
            radii: [
                r.top_left.into(),
                r.top_right.into(),
                r.bottom_right.into(),
                r.bottom_left.into(),
            ],
            offset: [
                shadow.offset.x.into(),
                shadow.offset.y.into(),
                spread.into(),
                blur.into(),
            ],
            metrics: [smoothing, u8::from(shadow.inset) as f32, 0., 0.],
            color: [color.r, color.g, color.b, color.a * opacity],
        },
    )
}
