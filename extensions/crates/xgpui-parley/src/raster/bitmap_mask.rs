use super::*;
use skrifa::bitmap::{BitmapData, BitmapFormat, BitmapGlyph, BitmapStrikes, MaskData};
use skrifa::raw::TableProvider;

fn strike<'a>(
    font: &FontRef<'a>,
    glyph: skrifa::GlyphId,
    size: FontSize,
) -> Option<(BitmapGlyph<'a>, MaskData<'a>)> {
    [BitmapFormat::Ebdt, BitmapFormat::Cbdt]
        .into_iter()
        .find_map(|format| {
            let bitmap = BitmapStrikes::with_format(font, format)?.glyph_for_size(size, glyph)?;
            let BitmapData::Mask(mask) = bitmap.data.clone() else {
                return None;
            };
            Some((bitmap, mask))
        })
}

#[derive(Default)]
pub(super) struct BitmapMask {
    pub bounds: Bounds<DevicePixels>,
    pub coverage: Vec<u8>,
}

pub(super) fn prepare(
    font: &FontRef,
    coords: &[NormalizedCoord],
    params: &RenderGlyphParams,
    ppem: f32,
) -> Result<Option<BitmapMask>> {
    let glyph = skrifa::GlyphId::new(params.glyph_id.0);
    let Some((bitmap, mask)) = strike(font, glyph, FontSize::new(ppem)) else {
        return Ok(None);
    };
    // At other sizes retain scalable outlines. Bitmap-only glyphs use the
    // strike selected by skrifa even when the font has an empty glyf table.
    if (ppem != bitmap.ppem_x || ppem != bitmap.ppem_y)
        && font
            .glyph_metrics(FontSize::unscaled(), LocationRef::new(coords))
            .bounds(glyph)
            .is_some_and(|b| b.x_max > b.x_min && b.y_max > b.y_min)
    {
        return Ok(None);
    }
    raster(&bitmap, mask, ppem, params.subpixel_variant).map(Some)
}

pub(super) fn raster(
    bitmap: &BitmapGlyph,
    mask: MaskData,
    ppem: f32,
    subpixel: gpui::Point<u8>,
) -> Result<BitmapMask> {
    ensure!(
        bitmap.ppem_x > 0. && bitmap.ppem_y > 0.,
        "invalid bitmap strike size"
    );
    let scale_x = ppem / bitmap.ppem_x;
    let scale_y = ppem / bitmap.ppem_y;
    let width = (bitmap.width as f32 * scale_x).round().max(1.);
    let height = (bitmap.height as f32 * scale_y).round().max(1.);
    ensure!(
        width <= MAX_EXTENT && height <= MAX_EXTENT,
        "bitmap mask exceeds raster limits"
    );
    let coverage = decode_mask(mask, bitmap.width as usize, bitmap.height as usize)?;
    if coverage.iter().all(|&value| value == 0) {
        return Ok(BitmapMask::default());
    }
    // EBDT/CBDT horizontal mask bearings are relative to the upper-left pixel.
    // Snap to the device grid to keep the original coverage at the strike size.
    let x = bitmap.inner_bearing_x * scale_x + subpixel.x as f32 / SUBPIXEL_VARIANTS_X as f32;
    let y = -bitmap.inner_bearing_y * scale_y + subpixel.y as f32 / SUBPIXEL_VARIANTS_Y as f32;
    let (width, height) = (width as usize, height as usize);
    let (src_w, src_h) = (bitmap.width as usize, bitmap.height as usize);
    let coverage = if (width, height) == (src_w, src_h) {
        coverage
    } else {
        // Sample at destination pixel centers; integral enlargement repeats
        // each original pixel exactly, preserving the bitmap design.
        let mut scaled = Vec::with_capacity(width * height);
        for y in 0..height {
            let source_row = ((2 * y + 1) * src_h / (2 * height)) * src_w;
            for x in 0..width {
                scaled.push(coverage[source_row + (2 * x + 1) * src_w / (2 * width)]);
            }
        }
        scaled
    };
    Ok(BitmapMask {
        bounds: Bounds::new(
            point(
                DevicePixels(x.round() as i32),
                DevicePixels(y.round() as i32),
            ),
            size(DevicePixels(width as i32), DevicePixels(height as i32)),
        ),
        coverage,
    })
}

/// Tight ink bounds for bitmap-only glyphs, in the font's unscaled y-up coordinates.
pub(crate) fn ink_bounds(font: &FontRef, glyph: skrifa::GlyphId) -> Result<Option<Bounds<f32>>> {
    let Some((bitmap, mask)) = strike(font, glyph, FontSize::unscaled()) else {
        return Ok(None);
    };
    let upem = f32::from(font.head()?.units_per_em());
    ensure!(
        bitmap.ppem_x > 0. && bitmap.ppem_y > 0.,
        "invalid bitmap strike size"
    );
    let width = bitmap.width as usize;
    let pixels = decode_mask(mask, width, bitmap.height as usize)?;
    let (mut left, mut top, mut right, mut bottom) = (width, bitmap.height as usize, 0, 0);
    for (i, &alpha) in pixels.iter().enumerate() {
        if alpha > 0 {
            let (x, y) = (i % width, i / width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right == 0 {
        return Ok(Some(Bounds::default()));
    }
    let (sx, sy) = (upem / bitmap.ppem_x, upem / bitmap.ppem_y);
    Ok(Some(Bounds::new(
        point(
            (bitmap.inner_bearing_x + left as f32) * sx,
            (bitmap.inner_bearing_y - bottom as f32) * sy,
        ),
        size((right - left) as f32 * sx, (bottom - top) as f32 * sy),
    )))
}

fn decode_mask(mut mask: MaskData<'_>, width: usize, height: usize) -> Result<Vec<u8>> {
    // An index subtable can allocate fixed-size records with trailing padding.
    // Give skrifa just the image payload, including any per-row byte padding.
    let row_bits = width * mask.bpp as usize;
    let len = if mask.is_packed {
        (row_bits * height).div_ceil(8)
    } else {
        row_bits.div_ceil(8) * height
    };
    mask.data = mask.data.get(..len).context("truncated bitmap mask")?;
    mask.decode(width as u32, height as u32)
        .map_err(|err| anyhow::anyhow!("invalid bitmap mask: {err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_preserves_gray_levels_and_row_alignment() -> Result<()> {
        for (bpp, is_packed, data, expected) in [
            (1, false, &[0xa0, 0x40][..], &[255, 0, 255, 0, 255, 0][..]),
            (
                2,
                false,
                &[0x18, 0xe4, 0][..],
                &[0, 85, 170, 255, 170, 85][..],
            ),
            (2, true, &[0x1b, 0x90][..], &[0, 85, 170, 255, 170, 85][..]),
            (
                4,
                true,
                &[0x05, 0xaf, 0x81][..],
                &[0, 85, 170, 255, 136, 17][..],
            ),
            (8, false, &[1, 2, 3, 4, 5, 6][..], &[1, 2, 3, 4, 5, 6][..]),
        ] {
            let mask = MaskData {
                bpp,
                is_packed,
                data,
            };
            assert_eq!(decode_mask(mask, 3, 2)?, expected);
        }
        Ok(())
    }
}
