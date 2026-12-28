//! CSS cursors for GPUI's custom cursors: each bitmap as a PNG data URL in an `image-set`.

use gpui::{CursorBitmap, CursorImage};
use wasm_bindgen::JsCast as _;

/// The CSS `cursor` value for `image`, or `None` when the browser accepts none of the forms
/// tried: unprefixed `image-set`, the `-webkit-` prefixed form, then the 1x bitmap alone.
pub(crate) fn css(image: &CursorImage, browser_window: &web_sys::Window) -> Option<String> {
    let hotspot = image.hotspot();
    let (x, y) = (
        f32::from(hotspot.x).round() as i32,
        f32::from(hotspot.y).round() as i32,
    );
    let logical_width = f32::from(image.size().width);
    let set: Vec<String> = image
        .bitmaps()
        .iter()
        .map(|bitmap| {
            let scale = bitmap.size().width.0 as f32 / logical_width;
            format!("url(\"{}\") {scale}x", png_data_url(bitmap))
        })
        .collect();
    let (base, _) = image.for_scale(1.0);
    let candidates = [
        format!("image-set({}) {x} {y}, default", set.join(", ")),
        format!("-webkit-image-set({}) {x} {y}, default", set.join(", ")),
        format!("url(\"{}\") {x} {y}, default", png_data_url(&base)),
    ];
    let probe = browser_window
        .document()?
        .create_element("div")
        .ok()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()?
        .style();
    candidates.into_iter().find(|candidate| {
        probe.set_property("cursor", candidate).is_ok()
            && probe
                .get_property_value("cursor")
                .is_ok_and(|value| !value.is_empty())
    })
}

/// A `data:image/png;base64,` URL of `bitmap`: an RGBA PNG whose image data is stored
/// uncompressed, which is plenty for cursor-sized bitmaps.
fn png_data_url(bitmap: &CursorBitmap) -> String {
    let (width, height) = (bitmap.size().width.0 as u32, bitmap.size().height.0 as u32);
    // Each row starts with filter type 0 (none).
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in bitmap.rgba().chunks_exact(width as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // 8 bits per channel, colour type 6 (RGBA), deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut png, b"IHDR", &header);
    push_chunk(&mut png, b"IDAT", &zlib_stored(&raw));
    push_chunk(&mut png, b"IEND", &[]);
    format!("data:image/png;base64,{}", base64(&png))
}

fn push_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

/// A zlib stream of `data` in stored (uncompressed) deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut blocks = data.chunks(0xffff).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let length = block.len() as u16;
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let triple = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - 6 * index) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_png_pieces_match_known_values() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        // zlib header, one final stored block of "abc", then the Adler-32 of "abc".
        assert_eq!(
            zlib_stored(b"abc"),
            [
                0x78, 0x01, 1, 3, 0, 0xfc, 0xff, b'a', b'b', b'c', 0x02, 0x4d, 0x01, 0x27
            ]
        );
    }
}
