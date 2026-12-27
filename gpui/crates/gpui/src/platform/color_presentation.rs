//! Window presentation intent, independent of native UI color types.

/// Presentation intent for one window. Existing UI colors retain sRGB meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowColorMode {
    /// Preserve the platform's existing presentation behavior.
    #[default]
    Default,
    /// Compose SDR wide-gamut content with ordinary sRGB controls.
    WideGamutSdr,
}

/// Why negotiated output differs from the requested presentation class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowColorFallback {
    /// The host explicitly maps wide content to an SDR display's sRGB output.
    SdrDisplay,
    /// Another platform policy restricts presentation.
    PlatformPolicy,
    /// The window negotiated wide output, but OS color management is off, so the OS
    /// is expected to clamp it to sRGB. `effective` is unchanged.
    ColorManagementDisabled,
}

/// Pixel encoding of the display link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayColorEncoding {
    /// Full-resolution RGB.
    Rgb,
    /// YCbCr with 4:4:4 chroma.
    YCbCr444,
    /// YCbCr with 4:2:2 chroma.
    YCbCr422,
    /// YCbCr with 4:2:0 chroma.
    YCbCr420,
    /// Single-channel intensity.
    Intensity,
}

/// What the OS reports about the display a window is on. Every field is `None`
/// when the platform cannot say; `None` means unknown, not unsupported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisplayColorInfo {
    /// Bits per color channel on the active signal (for example 8 or 10).
    pub bits_per_channel: Option<u8>,
    /// Pixel encoding of the active signal.
    pub encoding: Option<DisplayColorEncoding>,
    /// Whether the OS can manage color for this display (Windows Advanced Color).
    pub os_color_management_supported: Option<bool>,
    /// Whether OS color management is on for this display. When it is off, the OS
    /// may clamp wide-gamut output to sRGB even though the window negotiated it.
    pub os_color_management_enabled: Option<bool>,
}

/// An immutable snapshot of one window's negotiated presentation configuration.
/// Effective mode describes the next-frame configuration, not monitor delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowColorStatus {
    requested: WindowColorMode,
    effective: WindowColorMode,
    supports_wide_gamut_sdr: bool,
    display_wide_gamut: Option<bool>,
    fallback: Option<WindowColorFallback>,
    pending: bool,
    display: Option<DisplayColorInfo>,
}
impl WindowColorStatus {
    /// Construct a backend report. This does not change a window's configuration.
    pub fn new(
        requested: WindowColorMode,
        effective: WindowColorMode,
        supports_wide_gamut_sdr: bool,
        display_wide_gamut: Option<bool>,
        fallback: Option<WindowColorFallback>,
    ) -> Self {
        Self {
            requested,
            effective,
            supports_wide_gamut_sdr,
            display_wide_gamut,
            fallback,
            pending: false,
            display: None,
        }
    }
    /// Mark the requested mode as accepted but not yet negotiated. A pending
    /// request is not a fallback: `effective` still describes the old mode.
    pub fn with_pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }
    /// Attach what the OS reports about the display.
    pub fn with_display(mut self, display: Option<DisplayColorInfo>) -> Self {
        self.display = display;
        self
    }
    /// Whether the last request is queued for the next frame rather than applied.
    pub fn is_pending(&self) -> bool {
        self.pending
    }
    /// OS-reported display color details, if the platform provides them.
    pub fn display(&self) -> Option<DisplayColorInfo> {
        self.display
    }
    /// The most recently accepted request.
    pub fn requested(&self) -> WindowColorMode {
        self.requested
    }
    /// The negotiated output class; independent of internal working textures.
    pub fn effective(&self) -> WindowColorMode {
        self.effective
    }
    /// Whether this backend can negotiate wide-gamut SDR presentation.
    pub fn supports_wide_gamut_sdr(&self) -> bool {
        self.supports_wide_gamut_sdr
    }
    /// Whether automatic P3 output is appropriate on the current display.
    /// Unknown primaries allow negotiation. A known narrow profile or an
    /// explicit fallback calls for an sRGB preview. This is not calibration.
    /// Request wide SDR even if the initial profile is unavailable, since
    /// some platforms only report primaries after negotiation.
    pub fn can_present_wide_gamut_sdr(&self) -> bool {
        self.supports_wide_gamut_sdr
            && self.display_wide_gamut != Some(false)
            && self.fallback.is_none()
    }

    /// Whether to use P3 content for this frame instead of an sRGB preview.
    /// A queued request leaves the currently effective mode in force.
    /// Use `effective` directly for low-level surface format validation.
    pub fn is_presenting_wide_gamut_sdr(&self) -> bool {
        self.effective == WindowColorMode::WideGamutSdr && self.can_present_wide_gamut_sdr()
    }

    /// OS display-profile evidence; `None` means unknown, not unsupported.
    pub fn display_wide_gamut(&self) -> Option<bool> {
        self.display_wide_gamut
    }
    /// The reason for an active output fallback, if any.
    pub fn fallback(&self) -> Option<WindowColorFallback> {
        self.fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3_content_follows_effective_mode_and_display_evidence() {
        use WindowColorFallback::*;
        use WindowColorMode::{Default as Sdr, WideGamutSdr as Wide};
        for (mode, support, display, fallback, capable, active) in [
            (Sdr, true, None, None, true, false),
            (Wide, true, None, None, true, true),
            (Wide, true, Some(true), None, true, true),
            (Wide, true, Some(false), None, false, false),
            (Wide, false, Some(true), None, false, false),
            (
                Wide,
                true,
                Some(true),
                Some(ColorManagementDisabled),
                false,
                false,
            ),
            (Wide, true, None, Some(PlatformPolicy), false, false),
            (Sdr, true, None, Some(SdrDisplay), false, false),
        ] {
            let status = WindowColorStatus::new(Wide, mode, support, display, fallback);
            assert_eq!(status.can_present_wide_gamut_sdr(), capable, "{status:?}");
            assert_eq!(status.is_presenting_wide_gamut_sdr(), active, "{status:?}");
        }
        for (requested, current, active) in [(Wide, Sdr, false), (Sdr, Wide, true)] {
            let status =
                WindowColorStatus::new(requested, current, true, None, None).with_pending(true);
            assert_eq!(status.is_presenting_wide_gamut_sdr(), active);
        }
    }

    #[test]
    fn pending_and_display_are_additive_and_default_to_absent() {
        let base = WindowColorStatus::new(
            WindowColorMode::WideGamutSdr,
            WindowColorMode::Default,
            true,
            None,
            None,
        );
        assert!(!base.is_pending());
        assert_eq!(base.display(), None);
        let mut info = DisplayColorInfo::default();
        info.bits_per_channel = Some(10);
        let full = base.with_pending(true).with_display(Some(info));
        assert!(full.is_pending());
        assert_eq!(full.display().unwrap().bits_per_channel, Some(10));
        // A queued change leaves `effective` stale and reports no fallback.
        assert_eq!(full.effective(), WindowColorMode::Default);
        assert_eq!(full.fallback(), None);
    }
}
