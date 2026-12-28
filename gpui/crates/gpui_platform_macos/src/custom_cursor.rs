//! AppKit cursors for GPUI's custom cursors.

use std::{cell::RefCell, collections::HashMap, ptr};

use gpui::{CursorBitmap, CursorImage, CustomCursor};
use objc2::{
    AnyThread as _, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_app_kit::{NSCursor, NSImage};
use objc2_foundation::{NSInteger, NSPoint, NSSize, NSString, NSUInteger};

thread_local! {
    /// The registered cursors. AppKit cursors are used on the main thread, where GPUI
    /// registers and shows them.
    static CURSORS: RefCell<HashMap<CustomCursor, Retained<NSCursor>>> = RefCell::default();
}

/// `NSBitmapFormatAlphaNonpremultiplied`: the bitmaps hold straight alpha.
const ALPHA_NONPREMULTIPLIED: NSUInteger = 1 << 1;

/// Builds the AppKit cursor for `image`, keeping it for [`native`].
pub(crate) fn register(cursor: CustomCursor, image: &CursorImage) {
    let Some(native) = build(image) else {
        log::warn!(
            "custom cursor {} could not be built; the arrow is shown instead",
            cursor.id()
        );
        return;
    };
    CURSORS.with_borrow_mut(|cursors| cursors.insert(cursor, native));
}

/// The AppKit cursor registered for `cursor`, if it was built.
pub(crate) fn native(cursor: CustomCursor) -> Option<Retained<NSCursor>> {
    CURSORS.with_borrow(|cursors| cursors.get(&cursor).cloned())
}

/// An `NSImage` holding a bitmap for each of the cursor's scales, all drawn at its logical size
/// so AppKit picks the sharpest for each display, and a cursor pointing at its hotspot.
fn build(image: &CursorImage) -> Option<Retained<NSCursor>> {
    let points = NSSize::new(
        f32::from(image.size().width) as f64,
        f32::from(image.size().height) as f64,
    );
    let ns_image = NSImage::initWithSize(NSImage::alloc(), points);
    for bitmap in image.bitmaps() {
        let rep = bitmap_rep(bitmap)?;
        // SAFETY: `rep` is an NSBitmapImageRep, an NSImageRep, which answers `setSize:` and
        // which an NSImage accepts in `addRepresentation:`.
        unsafe {
            let _: () = msg_send![&*rep, setSize: points];
            let _: () = msg_send![&*ns_image, addRepresentation: &*rep];
        }
    }
    // NSCursor measures the hotspot from the image's top left, as GPUI does.
    let hotspot = NSPoint::new(
        f32::from(image.hotspot().x) as f64,
        f32::from(image.hotspot().y) as f64,
    );
    Some(NSCursor::initWithImage_hotSpot(
        NSCursor::alloc(),
        &ns_image,
        hotspot,
    ))
}

/// An `NSBitmapImageRep` holding a copy of `bitmap`'s straight-alpha RGBA pixels.
fn bitmap_rep(bitmap: &CursorBitmap) -> Option<Retained<AnyObject>> {
    let (width, height) = (bitmap.size().width.0, bitmap.size().height.0);
    let bytes_per_row = width as usize * 4;
    let color_space = NSString::from_str("NSDeviceRGBColorSpace");
    // SAFETY: the planes argument is null, so AppKit allocates the pixel buffer for the size and
    // layout given (8-bit RGBA, unplanar, `bytes_per_row` per row). `bitmapData` then points at
    // that buffer, `bytes_per_row * height` bytes long, which matches `bitmap.rgba()` because
    // `CursorBitmap::new` checked its length.
    unsafe {
        let class = objc2::class!(NSBitmapImageRep);
        let allocated: *mut AnyObject = msg_send![class, alloc];
        let rep: *mut AnyObject = msg_send![
            allocated,
            initWithBitmapDataPlanes: ptr::null_mut::<*mut u8>(),
            pixelsWide: width as NSInteger,
            pixelsHigh: height as NSInteger,
            bitsPerSample: 8 as NSInteger,
            samplesPerPixel: 4 as NSInteger,
            hasAlpha: Bool::YES,
            isPlanar: Bool::NO,
            colorSpaceName: &*color_space,
            bitmapFormat: ALPHA_NONPREMULTIPLIED,
            bytesPerRow: bytes_per_row as NSInteger,
            bitsPerPixel: 32 as NSInteger
        ];
        let rep = Retained::from_raw(rep)?;
        let data: *mut u8 = msg_send![&*rep, bitmapData];
        if data.is_null() {
            return None;
        }
        ptr::copy_nonoverlapping(bitmap.rgba().as_ptr(), data, bitmap.rgba().len());
        Some(rep)
    }
}
