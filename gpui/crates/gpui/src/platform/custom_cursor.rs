//! Cursors drawn from an application's own images.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use anyhow::{Context as _, Result, ensure};
use smallvec::SmallVec;

use crate::{DevicePixels, Pixels, Point, Size, point, px};

/// A cursor registered with [`App::register_cursor`](crate::App::register_cursor), shown
/// with [`CursorStyle::Custom`](crate::CursorStyle::Custom).
///
/// It is a small handle: copying it doesn't copy the image. Registered cursors last for the
/// life of the app.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomCursor(u32);

impl CustomCursor {
    /// A cursor id no other registration has used.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The cursor's id, unique within the process. Platform backends key their native
    /// cursors by it.
    pub fn id(self) -> u32 {
        self.0
    }
}

/// The picture of a custom cursor: its size and hotspot in logical pixels, and one or more
/// bitmaps of it at different scales.
///
/// A platform shows the bitmap that best fits a display's scale factor, resampling it when
/// no bitmap matches exactly. Give a bitmap for each scale you expect (1x and 2x cover most
/// displays) or use [`CursorImage::from_svg`], which draws 1x, 2x and 3x.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorImage {
    size: Size<Pixels>,
    hotspot: Point<Pixels>,
    bitmaps: SmallVec<[CursorBitmap; 3]>,
}

/// One bitmap of a [`CursorImage`]: straight (not premultiplied) RGBA, 8 bits per channel,
/// in rows from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorBitmap {
    size: Size<DevicePixels>,
    rgba: Arc<[u8]>,
}

impl CursorBitmap {
    /// A bitmap of `size` from straight-alpha RGBA bytes, four per pixel, in rows from the top.
    pub fn new(size: Size<DevicePixels>, rgba: impl Into<Arc<[u8]>>) -> Result<Self> {
        let rgba = rgba.into();
        let (width, height) = (size.width.0, size.height.0);
        ensure!(
            width > 0 && height > 0,
            "a cursor bitmap can't be empty: {width}x{height}"
        );
        ensure!(
            rgba.len() == width as usize * height as usize * 4,
            "a {width}x{height} cursor bitmap needs {} bytes of RGBA, not {}",
            width as usize * height as usize * 4,
            rgba.len()
        );
        Ok(Self { size, rgba })
    }

    /// The bitmap's size in device pixels.
    pub fn size(&self) -> Size<DevicePixels> {
        self.size
    }

    /// The bitmap's pixels: straight-alpha RGBA, four bytes per pixel, in rows from the top.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The pixels as premultiplied BGRA, as most platform cursor APIs take them.
    pub fn premultiplied_bgra(&self) -> Vec<u8> {
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[red, green, blue, alpha]| {
                let scale = |channel: u8| ((channel as u32 * alpha as u32 + 127) / 255) as u8;
                [scale(blue), scale(green), scale(red), alpha]
            })
            .collect()
    }

    /// This bitmap resampled to `size`, averaging the pixels each new pixel covers.
    fn resampled(&self, size: Size<DevicePixels>) -> Self {
        if size == self.size {
            return self.clone();
        }
        let (source_width, source_height) =
            (self.size.width.0 as usize, self.size.height.0 as usize);
        let (width, height) = (size.width.0.max(1) as usize, size.height.0.max(1) as usize);
        let x_ratio = source_width as f32 / width as f32;
        let y_ratio = source_height as f32 / height as f32;
        // How much of source pixel `index` the span `start..end` covers.
        let coverage = |index: usize, start: f32, end: f32| {
            (end.min(index as f32 + 1.0) - start.max(index as f32)).max(0.0)
        };
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let (top, bottom) = (y as f32 * y_ratio, (y + 1) as f32 * y_ratio);
            for x in 0..width {
                let (left, right) = (x as f32 * x_ratio, (x + 1) as f32 * x_ratio);
                // Average in premultiplied space, so clear pixels don't darken the edges.
                let mut sum = [0.0f32; 4];
                let mut weight = 0.0;
                for source_y in top.floor() as usize..(bottom.ceil() as usize).min(source_height) {
                    let y_cover = coverage(source_y, top, bottom);
                    for source_x in left.floor() as usize..(right.ceil() as usize).min(source_width)
                    {
                        let cover = y_cover * coverage(source_x, left, right);
                        let pixel = &self.rgba[(source_y * source_width + source_x) * 4..][..4];
                        let alpha = pixel[3] as f32 / 255.0;
                        for channel in 0..3 {
                            sum[channel] += pixel[channel] as f32 * alpha * cover;
                        }
                        sum[3] += alpha * cover;
                        weight += cover;
                    }
                }
                let alpha = if weight > 0.0 { sum[3] / weight } else { 0.0 };
                for channel in sum.iter().take(3) {
                    let value = if alpha > 0.0 {
                        channel / weight / alpha
                    } else {
                        0.0
                    };
                    rgba.push(value.round().clamp(0.0, 255.0) as u8);
                }
                rgba.push((alpha * 255.0).round().clamp(0.0, 255.0) as u8);
            }
        }
        Self {
            size: Size::new(DevicePixels(width as i32), DevicePixels(height as i32)),
            rgba: rgba.into(),
        }
    }
}

impl CursorImage {
    /// A cursor `size` logical pixels across, pointing at `hotspot` (measured from its
    /// top left), drawn by `bitmap`. Add bitmaps for other scales with
    /// [`with_bitmap`](Self::with_bitmap).
    pub fn new(size: Size<Pixels>, hotspot: Point<Pixels>, bitmap: CursorBitmap) -> Result<Self> {
        ensure!(
            size.width > px(0.) && size.height > px(0.),
            "a cursor can't be empty: {size:?}"
        );
        ensure!(
            (0.0..=f32::from(size.width)).contains(&f32::from(hotspot.x))
                && (0.0..=f32::from(size.height)).contains(&f32::from(hotspot.y)),
            "a cursor's hotspot {hotspot:?} must lie within its {size:?}"
        );
        Ok(Self {
            size,
            hotspot,
            bitmaps: SmallVec::from_iter([bitmap]),
        })
    }

    /// The cursor with another bitmap, for another scale.
    pub fn with_bitmap(mut self, bitmap: CursorBitmap) -> Self {
        self.bitmaps.push(bitmap);
        self.bitmaps.sort_by_key(|bitmap| bitmap.size.width.0);
        self
    }

    /// A cursor drawn from SVG data, `size` logical pixels across and pointing at `hotspot`,
    /// with bitmaps at 1x, 2x and 3x. The SVG is stretched to `size`. Text in the SVG isn't
    /// drawn: convert it to paths.
    pub fn from_svg(svg: &[u8], size: Size<Pixels>, hotspot: Point<Pixels>) -> Result<Self> {
        let tree =
            usvg::Tree::from_data(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .context("the cursor's SVG can't be read")?;
        let bitmap = |scale: f32| -> Result<CursorBitmap> {
            let pixels =
                size.map(|length| DevicePixels((f32::from(length) * scale).round().max(1.) as i32));
            let mut pixmap =
                resvg::tiny_skia::Pixmap::new(pixels.width.0 as u32, pixels.height.0 as u32)
                    .context("the cursor is too large to draw")?;
            let tree_size = tree.size();
            let transform = resvg::tiny_skia::Transform::from_scale(
                pixels.width.0 as f32 / tree_size.width(),
                pixels.height.0 as f32 / tree_size.height(),
            );
            resvg::render(&tree, transform, &mut pixmap.as_mut());
            let rgba: Vec<u8> = pixmap
                .pixels()
                .iter()
                .flat_map(|pixel| {
                    let pixel = pixel.demultiply();
                    [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
                })
                .collect();
            CursorBitmap::new(pixels, rgba)
        };
        Ok(Self::new(size, hotspot, bitmap(1.)?)?
            .with_bitmap(bitmap(2.)?)
            .with_bitmap(bitmap(3.)?))
    }

    /// The cursor's size in logical pixels.
    pub fn size(&self) -> Size<Pixels> {
        self.size
    }

    /// The point the cursor points at, in logical pixels from its top left.
    pub fn hotspot(&self) -> Point<Pixels> {
        self.hotspot
    }

    /// The cursor's bitmaps, smallest first.
    pub fn bitmaps(&self) -> &[CursorBitmap] {
        &self.bitmaps
    }

    /// The cursor at `scale_factor` device pixels per logical pixel: a bitmap of exactly
    /// that size, resampled from the nearest larger one (or the largest) when none matches,
    /// and the hotspot in its device pixels. For platform backends.
    pub fn for_scale(&self, scale_factor: f32) -> (CursorBitmap, Point<DevicePixels>) {
        let scale_factor = if scale_factor.is_finite() && scale_factor > 0. {
            scale_factor
        } else {
            1.
        };
        let pixels = self
            .size
            .map(|length| DevicePixels((f32::from(length) * scale_factor).round().max(1.) as i32));
        let source = self
            .bitmaps
            .iter()
            .find(|bitmap| bitmap.size.width >= pixels.width && bitmap.size.height >= pixels.height)
            .or(self.bitmaps.last())
            .expect("a cursor image has at least one bitmap");
        let hotspot = point(
            DevicePixels(
                ((f32::from(self.hotspot.x) * scale_factor).round() as i32)
                    .clamp(0, pixels.width.0 - 1),
            ),
            DevicePixels(
                ((f32::from(self.hotspot.y) * scale_factor).round() as i32)
                    .clamp(0, pixels.height.0 - 1),
            ),
        );
        (source.resampled(pixels), hotspot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::size;

    fn solid(width: i32, height: i32, rgba: [u8; 4]) -> CursorBitmap {
        CursorBitmap::new(
            size(DevicePixels(width), DevicePixels(height)),
            rgba.repeat((width * height) as usize),
        )
        .unwrap()
    }

    #[test]
    fn a_cursor_checks_its_bitmap_and_hotspot() {
        let pixels = size(DevicePixels(2), DevicePixels(2));
        assert!(
            CursorBitmap::new(pixels, vec![0; 15]).is_err(),
            "too few bytes"
        );
        assert!(CursorBitmap::new(size(DevicePixels(0), DevicePixels(2)), vec![]).is_err());
        let bitmap = solid(2, 2, [0, 0, 0, 255]);
        let logical = size(px(2.), px(2.));
        assert!(CursorImage::new(logical, point(px(1.), px(1.)), bitmap.clone()).is_ok());
        assert!(CursorImage::new(logical, point(px(3.), px(1.)), bitmap.clone()).is_err());
        assert!(CursorImage::new(size(px(0.), px(2.)), point(px(0.), px(0.)), bitmap).is_err());
    }

    #[test]
    fn a_cursor_picks_or_resamples_the_bitmap_for_a_scale() {
        let logical = size(px(4.), px(2.));
        let cursor = CursorImage::new(
            logical,
            point(px(1.), px(1.)),
            solid(8, 4, [255, 0, 0, 255]),
        )
        .unwrap()
        .with_bitmap(solid(4, 2, [0, 0, 255, 255]));
        assert_eq!(
            cursor.bitmaps()[0].size().width,
            DevicePixels(4),
            "smallest first"
        );
        // (scale, bitmap size, first pixel, hotspot)
        let cases = [
            (1.0, (4, 2), [0, 0, 255, 255], (1, 1)),
            (2.0, (8, 4), [255, 0, 0, 255], (2, 2)),
            (1.5, (6, 3), [255, 0, 0, 255], (2, 2)),
            (3.0, (12, 6), [255, 0, 0, 255], (3, 3)),
            (f32::NAN, (4, 2), [0, 0, 255, 255], (1, 1)),
        ];
        for (scale, (width, height), first, (x, y)) in cases {
            let (bitmap, hotspot) = cursor.for_scale(scale);
            assert_eq!(
                bitmap.size(),
                size(DevicePixels(width), DevicePixels(height)),
                "{scale}"
            );
            assert_eq!(bitmap.rgba()[..4], first, "{scale}");
            assert_eq!(hotspot, point(DevicePixels(x), DevicePixels(y)), "{scale}");
        }
    }

    #[test]
    fn resampling_averages_coverage_without_darkening_edges() {
        // A white pixel beside a clear one halves to half-transparent white, not grey.
        let bitmap = CursorBitmap::new(
            size(DevicePixels(2), DevicePixels(1)),
            vec![255, 255, 255, 255, 0, 0, 0, 0],
        )
        .unwrap();
        let half = bitmap.resampled(size(DevicePixels(1), DevicePixels(1)));
        assert_eq!(half.rgba(), [255, 255, 255, 128]);
        assert_eq!(
            CursorBitmap::new(
                size(DevicePixels(1), DevicePixels(1)),
                vec![200, 100, 50, 128]
            )
            .unwrap()
            .premultiplied_bgra(),
            [25, 50, 100, 128]
        );
    }

    #[test]
    fn an_svg_cursor_is_drawn_at_three_scales() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="6"><rect width="10" height="6" fill="#00f"/></svg>"##;
        let cursor =
            CursorImage::from_svg(svg, size(px(10.), px(6.)), point(px(5.), px(3.))).unwrap();
        let widths: Vec<i32> = cursor
            .bitmaps()
            .iter()
            .map(|bitmap| bitmap.size().width.0)
            .collect();
        assert_eq!(widths, [10, 20, 30]);
        assert_eq!(cursor.bitmaps()[1].rgba()[..4], [0, 0, 255, 255]);
        assert!(
            CursorImage::from_svg(b"not svg", size(px(1.), px(1.)), point(px(0.), px(0.))).is_err()
        );
    }

    #[test]
    fn each_registration_gets_its_own_id() {
        assert_ne!(CustomCursor::next(), CustomCursor::next());
    }
}
