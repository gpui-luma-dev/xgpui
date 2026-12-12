//! Custom cursors (#574): an application's own SVG cursors, registered once and shown on hover
//! like any built-in cursor, with a scrub field that uses a compact one.

use gpui::{prelude::*, *};

/// A compact left–right scrub cursor: a short bar with two arrowheads, outlined for contrast.
const SCRUB_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="10" viewBox="0 0 16 10">
<path d="M1 5 L5 1.5 V3.5 H11 V1.5 L15 5 L11 8.5 V6.5 H5 V8.5 Z" fill="#111" stroke="#fff" stroke-width="1" stroke-linejoin="round"/>
</svg>"##;

/// A precise pick cursor: a small ring with a centre dot.
const PICK_SVG: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="13" height="13" viewBox="0 0 13 13">
<circle cx="6.5" cy="6.5" r="5" fill="none" stroke="#fff" stroke-width="3"/>
<circle cx="6.5" cy="6.5" r="5" fill="none" stroke="#111" stroke-width="1.2"/>
<circle cx="6.5" cy="6.5" r="1" fill="#e5484d"/>
</svg>"##;

/// A coloured arrow, pointing from its top-left corner.
const ARROW_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="20" viewBox="0 0 14 20">
<path d="M1 1 V16 L5 12.5 L8 19 L10.5 18 L7.5 11.5 H13 Z" fill="#3e63dd" stroke="#fff" stroke-width="1.2" stroke-linejoin="round"/>
</svg>"##;

/// A large badge, to judge how sharp each scale's bitmap is.
const BADGE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32">
<circle cx="16" cy="16" r="14" fill="#30a46c" stroke="#fff" stroke-width="2"/>
<path d="M9 16.5 L14 21 L23 11" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

/// One cursor in the gallery.
struct CursorSpec {
    name: &'static str,
    /// What the tile says about the cursor.
    about: &'static str,
    svg: &'static [u8],
    /// Logical size in points.
    size: (f32, f32),
    /// Hotspot in points from the top left.
    hotspot: (f32, f32),
}

const CURSORS: [CursorSpec; 4] = [
    CursorSpec {
        name: "Scrub",
        about: "16×10 pt, hotspot at the centre",
        svg: SCRUB_SVG,
        size: (16., 10.),
        hotspot: (8., 5.),
    },
    CursorSpec {
        name: "Pick",
        about: "13×13 pt, hotspot at the centre dot",
        svg: PICK_SVG,
        size: (13., 13.),
        hotspot: (6.5, 6.5),
    },
    CursorSpec {
        name: "Arrow",
        about: "14×20 pt, hotspot at the tip",
        svg: ARROW_SVG,
        size: (14., 20.),
        hotspot: (1., 1.),
    },
    CursorSpec {
        name: "Badge",
        about: "32×32 pt, to check sharpness",
        svg: BADGE_SVG,
        size: (32., 32.),
        hotspot: (16., 16.),
    },
];

pub(super) fn open(cx: &mut App) -> anyhow::Result<()> {
    let mut cursors = Vec::with_capacity(CURSORS.len());
    for spec in CURSORS {
        let (width, height) = spec.size;
        let (x, y) = spec.hotspot;
        let image =
            CursorImage::from_svg(spec.svg, size(px(width), px(height)), point(px(x), px(y)))?;
        cursors.push((spec.name, spec.about, cx.register_cursor(image)));
    }
    let bounds = Bounds::centered(None, size(px(720.), px(440.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Custom cursor gallery".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| {
            cx.new(|_| CustomCursorGallery {
                cursors,
                value: 0.0,
                drag: None,
            })
        },
    )?;
    Ok(())
}

struct CustomCursorGallery {
    cursors: Vec<(&'static str, &'static str, CustomCursor)>,
    /// The scrub field's value, from -100 to 100.
    value: f32,
    /// A scrub under way: where the pointer started, the value then, and the pill's cursor,
    /// which the window keeps until the button is released.
    drag: Option<(Pixels, f32, CursorStyle)>,
}

impl CustomCursorGallery {
    fn scrub_cursor(&self) -> CursorStyle {
        CursorStyle::Custom(self.cursors[0].2)
    }

    fn tile(name: &'static str, about: &'static str, cursor: CustomCursor) -> impl IntoElement {
        div()
            .id(name)
            .w(px(156.))
            .h(px(84.))
            .p_2()
            .flex()
            .flex_col()
            .justify_end()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(0xc4cfd9))
            .bg(rgb(0xffffff))
            .hover(|tile| tile.bg(rgb(0xe3efff)))
            .cursor(CursorStyle::Custom(cursor))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(div().text_xs().text_color(rgb(0x5b6b7a)).child(about))
    }

    /// A pill you drag sideways to change its value, showing the compact scrub cursor while
    /// hovered and dragged, beside one that uses the platform's resize cursor.
    fn scrub_field(
        &self,
        id: &'static str,
        label: &'static str,
        cursor: CursorStyle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .w(px(220.))
            .h(px(26.))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .rounded_full()
            .border_1()
            .border_color(rgb(0xc4cfd9))
            .bg(rgb(0xffffff))
            .text_xs()
            .cursor(cursor)
            .child(label)
            .child(format!("{:+.0}", self.value))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some((event.position.x, this.value, cursor));
                    cx.notify();
                }),
            )
    }
}

impl Render for CustomCursorGallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scrub = self.scrub_cursor();
        let dragged_cursor = self.drag.map(|(.., cursor)| cursor);
        div()
            .id("custom-cursor-gallery")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0xf6f8fa))
            .text_color(rgb(0x17212b))
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some((start, value, _)) = this.drag {
                    let moved = f32::from(event.position.x - start);
                    this.value = (value + moved * 0.5).clamp(-100., 100.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            // While scrubbing, the window keeps the pill's cursor wherever the pointer goes.
            .when_some(dragged_cursor, |gallery, cursor| {
                gallery.child(
                    canvas(|_, _, _| {}, move |_, _, window, _| window.set_window_cursor_style(cursor))
                        .size_0(),
                )
            })
            .child(div().text_xl().font_weight(FontWeight::BOLD).child("Custom cursors"))
            .child(div().text_sm().child(
                "Each cursor is an SVG registered once with App::register_cursor and drawn at 1x, 2x \
                 and 3x; the platform shows the bitmap that fits the display. Hover a tile.",
            ))
            .child(div().flex().flex_wrap().gap_2().children(
                self.cursors
                    .iter()
                    .map(|&(name, about, cursor)| Self::tile(name, about, cursor)),
            ))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Scrubbing"))
            .child(div().text_sm().child(
                "Drag either pill sideways. The compact cursor leaves the value readable; the \
                 platform's resize cursor can cover it.",
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(self.scrub_field("scrub-custom", "Custom ↔", scrub, cx))
                    .child(self.scrub_field(
                        "scrub-platform",
                        "Platform ↔",
                        CursorStyle::ResizeLeftRight,
                        cx,
                    )),
            )
    }
}
