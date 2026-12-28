//! OS-reported color details for the display a window is on (Advanced Color info).
use super::policy::same_device_name;
use gpui::{DisplayColorEncoding, DisplayColorInfo};
use windows::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID},
};

/// Decode `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO` into the portable report.
/// Bit 0 supported, bit 1 enabled, bit 2 wide-color enforced, bit 3 force-disabled.
pub(super) fn decode(bits: u32, encoding: i32, bits_per_channel: u32) -> DisplayColorInfo {
    let mut info = DisplayColorInfo::default();
    info.bits_per_channel = u8::try_from(bits_per_channel).ok().filter(|b| *b > 0);
    info.encoding = match encoding {
        0 => Some(DisplayColorEncoding::Rgb),
        1 => Some(DisplayColorEncoding::YCbCr444),
        2 => Some(DisplayColorEncoding::YCbCr422),
        3 => Some(DisplayColorEncoding::YCbCr420),
        4 => Some(DisplayColorEncoding::Intensity),
        _ => None,
    };
    info.os_color_management_supported = Some(bits & 1 != 0);
    info.os_color_management_enabled = Some(bits & 2 != 0);
    info
}

/// Query the active target for the GDI device (for example `\\.\DISPLAY1`).
/// `None` when Windows cannot say; callers treat that as unknown.
pub(super) fn read(device_name: &[u16; 32]) -> Option<DisplayColorInfo> {
    let (adapter, id) = target(device_name)?;
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
            adapterId: adapter,
            id,
        },
        ..Default::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } != 0 {
        return None;
    }
    let bits = unsafe { info.Anonymous.value };
    Some(decode(bits, info.colorEncoding.0, info.bitsPerColorChannel))
}

fn target(device_name: &[u16; 32]) -> Option<(LUID, u32)> {
    for _ in 0..3 {
        let (mut paths_len, mut modes_len) = (0, 0);
        unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths_len, &mut modes_len)
                .ok()
                .ok()?;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_len as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes_len as usize];
        let result = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths_len,
                paths.as_mut_ptr(),
                &mut modes_len,
                modes.as_mut_ptr(),
                None,
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        result.ok().ok()?;
        for path in &paths[..paths_len as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0
                && same_device_name(&source.viewGdiDeviceName, device_name)
            {
                return Some((path.targetInfo.adapterId, path.targetInfo.id));
            }
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_maps_bits_encoding_and_depth() {
        let rows = [
            (
                0b0011,
                0,
                10,
                Some(10),
                Some(DisplayColorEncoding::Rgb),
                true,
                true,
            ),
            (
                0b0001,
                0,
                8,
                Some(8),
                Some(DisplayColorEncoding::Rgb),
                true,
                false,
            ),
            (
                0b0000,
                3,
                0,
                None,
                Some(DisplayColorEncoding::YCbCr420),
                false,
                false,
            ),
            (0b0010, 99, 300, None, None, false, true),
        ];
        for (bits, enc, depth, want_depth, want_enc, supported, enabled) in rows {
            let info = decode(bits, enc, depth);
            assert_eq!(info.bits_per_channel, want_depth);
            assert_eq!(info.encoding, want_enc);
            assert_eq!(info.os_color_management_supported, Some(supported));
            assert_eq!(info.os_color_management_enabled, Some(enabled));
        }
    }

    /// Probe the machine this runs on: `cargo test -p xgpui-windows probe_active_display -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_active_display() {
        let mut name = [0u16; 32];
        for (i, c) in "\\\\.\\DISPLAY1".encode_utf16().enumerate() {
            name[i] = c;
        }
        println!("{:?}", read(&name));
    }
}
