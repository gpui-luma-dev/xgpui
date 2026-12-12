//! Win32 cursors for GPUI's custom cursors.

use std::{ffi::c_void, mem, ptr, sync::Mutex};

use anyhow::{Context as _, Result};
use gpui::{CursorBitmap, CursorImage, CustomCursor, DevicePixels, Point};
use windows::Win32::{
    Graphics::Gdi::{
        BI_BITFIELDS, BITMAPINFO, BITMAPV5HEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, HGDIOBJ, ReleaseDC,
    },
    UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{CreateIconIndirect, HCURSOR, ICONINFO},
    },
};

use crate::SafeCursor;

/// The registered cursors, by id. Cursors last for the life of the app, so they are never
/// destroyed.
static CURSORS: Mutex<Vec<(CustomCursor, SafeCursor)>> = Mutex::new(Vec::new());

/// Builds the Win32 cursor for `image` at the system's scale, keeping it for [`native`].
pub(crate) fn register(cursor: CustomCursor, image: &CursorImage) {
    // SAFETY: GetDpiForSystem has no preconditions.
    let scale_factor = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (bitmap, hotspot) = image.for_scale(scale_factor);
    match create(&bitmap, hotspot) {
        Ok(native) => {
            if let Ok(mut cursors) = CURSORS.lock() {
                cursors.push((cursor, native.into()));
            }
        }
        Err(error) => log::warn!(
            "custom cursor {} could not be built; the arrow is shown instead: {error:#}",
            cursor.id()
        ),
    }
}

/// The Win32 cursor registered for `cursor`, if it was built.
pub(crate) fn native(cursor: CustomCursor) -> Option<HCURSOR> {
    let cursors = CURSORS.lock().ok()?;
    cursors
        .iter()
        .find(|(registered, _)| *registered == cursor)
        .map(|(_, native)| **native)
}

/// A cursor from a 32-bit top-down DIB of `bitmap`'s pixels, with straight alpha as Win32
/// icons take it, and an empty mask.
fn create(bitmap: &CursorBitmap, hotspot: Point<DevicePixels>) -> Result<HCURSOR> {
    let (width, height) = (bitmap.size().width.0, bitmap.size().height.0);
    let header = BITMAPV5HEADER {
        bV5Size: mem::size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: width,
        // Negative: rows run from the top, as the bitmap's do.
        bV5Height: -height,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        ..Default::default()
    };
    // SAFETY: `header` describes a `width` x `height` 32-bit DIB, so CreateDIBSection points
    // `bits` at `width * height * 4` bytes, the length of the BGRA copy written into it. The
    // screen DC is released and the bitmaps deleted once the cursor holds its own copies.
    unsafe {
        let screen = GetDC(None);
        let mut bits: *mut c_void = ptr::null_mut();
        let color = CreateDIBSection(
            Some(screen),
            &header as *const BITMAPV5HEADER as *const BITMAPINFO,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        );
        ReleaseDC(None, screen);
        let color = color.context("CreateDIBSection failed")?;
        anyhow::ensure!(!bits.is_null(), "CreateDIBSection gave no pixels");
        let bgra: Vec<u8> = bitmap
            .rgba()
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect();
        ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
        let mask = CreateBitmap(width, height, 1, 1, None);
        let info = ICONINFO {
            fIcon: false.into(),
            xHotspot: hotspot.x.0 as u32,
            yHotspot: hotspot.y.0 as u32,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        Ok(HCURSOR(icon.context("CreateIconIndirect failed")?.0))
    }
}
