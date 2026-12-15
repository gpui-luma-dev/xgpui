use crate::{
    ActiveTooltip, AnyView, App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId,
    HighlightStyle, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ProvidedTextLayout, SharedString,
    Size, TextLayoutRequest, TextOverflow, TextRun, TextStyle, TooltipId, TruncateFrom, WhiteSpace,
    Window, WrappedLine, WrappedLineLayout, register_tooltip_mouse_handlers, set_tooltip_on_window,
};
use anyhow::Context as _;
use gpui_util::ResultExt;
use itertools::Itertools;
use smallvec::SmallVec;
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    mem,
    ops::{Deref, DerefMut, Range},
    rc::Rc,
    sync::Arc,
};

/// An [`Element`] that renders text.
///
/// In general, [`Text`] objects should be created via the [`text`] macro:
/// ```rust
/// # use gpui::*;
/// # fn render() -> impl IntoElement {
/// div().child(text!("hello"))
/// # }
/// ```
/// ## IDs and Accessibility
///
/// [`Text`] elements have an ID. This ID is primarily used to produce nodes in
/// the accessibility tree, which allows the text to be visible to screen
/// readers and other assistive technologies.
///
/// This ID is stable across frames. If the same text, with the same ID, is
/// present in two consecutive frames, no updates are reported to the screen
/// reader. If the text changes, but the ID stays the same, then the screen
/// reader will be notified that a text node's content has changed. **However**,
/// if the ID changes, then the screen reader will be notified that a node has
/// been removed, and a new node has been added.
///
/// When using the [`text`] macro, each invocation of the macro will get a
/// unique ID, derived from its position in the source code (filename, line, and
/// column). For example:
/// ```rust
/// # use gpui::*;
/// let x = text!("hello");
/// let y = text!("hello");
/// // not equal, because different `text!` invocations produced them
/// assert_ne!(x.id(), y.id());
///
/// fn make_text(s: &str) -> Text { text!(s) }
/// let x = make_text("hello");
/// let y = make_text("hello");
/// // equal, because the same `text!` invocation produced them
/// assert_eq!(x.id(), y.id());
/// ```
/// When the contents of an invocation of [`text`] do not change, this
/// distinction is less relevant (with the caveat that you still need to take
/// care to ensure that duplicate IDs do not appear).
///
/// However, when a [`text`] invocation's argument *does* change, you should
/// consider whether this change should be reported as a node "updating its
/// contents", or an old node being destroyed and a new node being created.
#[derive(Debug, Clone)]
pub struct Text {
    id: Option<ElementId>,
    text: SharedString,
}

impl Text {
    /// Create a new [`Text`] element with a specific ID.
    ///
    /// If you want a unique ID to be assigned automatically, use the [`text`]
    /// macro. The docs for [`Text`] have more detail about choosing IDs.
    #[inline]
    pub const fn new(id: ElementId, text: SharedString) -> Self {
        Self { id: Some(id), text }
    }

    /// Create a new [`Text`] element that is inaccessible to screen readers.
    ///
    /// In order for text to be accessible to screen readers, it must have an ID
    /// provided. If you want text to be accessible, either use [`text`] to have
    /// an ID automatically assigned, or use [`Text::new`] to manually assign an
    /// ID.
    ///
    /// This function is intended for use inside custom UI components, where
    /// accessible properties may be set on parent containers.
    #[inline]
    pub const fn new_inaccessible(text: SharedString) -> Self {
        Self { id: None, text }
    }

    /// The ID of this [`Text`] element.
    #[inline]
    pub const fn id(&self) -> Option<&ElementId> {
        self.id.as_ref()
    }

    /// Produce a new [`Text`] with the given `id`.
    pub fn with_id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The text that this [`Text`] element will display.
    #[inline]
    pub const fn text(&self) -> &SharedString {
        &self.text
    }
}

impl Deref for Text {
    type Target = SharedString;
    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

impl DerefMut for Text {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.text
    }
}

/// Trivial hash function for the location information produced by the [`text`]
/// macro. Not covered by semver guarantees. Performance is not particularly
/// significant because it's only used on small strings in const contexts.
#[doc(hidden)]
pub const fn __hash_text_macro_location_unstable_do_not_use(s: &'static str) -> u64 {
    const BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;

    let bytes = s.as_bytes();
    let mut hash = BASIS;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash
}

/// Create a new [`Text`] element.
///
/// ```rust
/// # use gpui::*;
/// let a = text!("hello");
/// let b = text!(id = "farewell-message", "hello");
///
/// ```
///
/// Text created with this macro is *accessible*. The macro generates an ID
/// based on the source location. See the docs for [`Text`] for a more in-depth
/// explanation of the significance of the ID of a [`Text`] element.
#[macro_export]
macro_rules! text {
    (id = $id:expr, $text:expr) => {{ $crate::Text::new($id.into(), $text.into()) }};
    ($text:expr) => {{
        const ID: &'static str = concat!(file!(), "/", line!(), ":", column!());
        const HASH: u64 = $crate::__hash_text_macro_location_unstable_do_not_use(ID);
        $crate::Text::new($crate::ElementId::Integer(HASH), $text.into())
    }};
}

impl Element for Text {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        self.id.clone()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        if self.id.is_some() {
            Some(accesskit::Role::Label)
        } else {
            None
        }
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_value(self.text.to_string());
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        <SharedString as Element>::request_layout(&mut self.text, id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        <SharedString as Element>::prepaint(
            &mut self.text,
            id,
            inspector_id,
            bounds,
            request_layout,
            window,
            cx,
        )
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        <SharedString as Element>::paint(
            &mut self.text,
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }
}

impl Element for &'static str {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = TextLayout::default();
        let layout_id = state.layout(SharedString::new_static(self), None, window, cx);
        (layout_id, state)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.prepaint(bounds, self, window, cx)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        text_layout: &mut TextLayout,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.paint(self, window, cx)
    }
}

impl IntoElement for String {
    type Element = SharedString;

    fn into_element(self) -> Self::Element {
        self.into()
    }
}

impl IntoElement for Cow<'static, str> {
    type Element = SharedString;

    fn into_element(self) -> Self::Element {
        self.into()
    }
}

impl Element for SharedString {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = TextLayout::default();
        let layout_id = state.layout(self.clone(), None, window, cx);
        (layout_id, state)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.prepaint(bounds, self.as_ref(), window, cx)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.paint(self.as_ref(), window, cx)
    }
}

/// Renders text with runs of different styles.
///
/// Callers are responsible for setting the correct style for each run.
/// For text with a uniform style, you can usually avoid calling this constructor
/// and just pass text directly.
pub struct StyledText {
    text: SharedString,
    runs: Option<Vec<TextRun>>,
    delayed_highlights: Option<Vec<(Range<usize>, HighlightStyle)>>,
    delayed_font_family_overrides: Option<Vec<(Range<usize>, SharedString)>>,
    layout: TextLayout,
}

impl StyledText {
    /// Construct a new styled text element from the given string.
    pub fn new(text: impl Into<SharedString>) -> Self {
        StyledText {
            text: text.into(),
            runs: None,
            delayed_highlights: None,
            delayed_font_family_overrides: None,
            layout: TextLayout::default(),
        }
    }

    /// Get the layout for this element. This can be used to map indices to pixels and vice versa.
    pub fn layout(&self) -> &TextLayout {
        &self.layout
    }

    /// Set the styling attributes for the given text, as well as
    /// as any ranges of text that have had their style customized.
    pub fn with_default_highlights(
        self,
        default_style: &TextStyle,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        debug_assert!(
            self.delayed_highlights.is_none(),
            "Can't use `with_default_highlights` and `with_highlights`"
        );
        let runs = Self::compute_runs(&self.text, default_style, highlights);
        self.with_runs(runs)
    }

    /// Set the styling attributes for the given text, as well as
    /// as any ranges of text that have had their style customized.
    pub fn with_highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        debug_assert!(
            self.runs.is_none(),
            "Can't use `with_highlights` and `with_default_highlights`"
        );
        self.delayed_highlights = Some(
            highlights
                .into_iter()
                .inspect(|(run, _)| {
                    debug_assert!(self.text.is_char_boundary(run.start));
                    debug_assert!(self.text.is_char_boundary(run.end));
                })
                .collect::<Vec<_>>(),
        );
        self
    }

    fn compute_runs(
        text: &str,
        default_style: &TextStyle,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut ix = 0;
        for (range, highlight) in highlights {
            if ix < range.start {
                debug_assert!(text.is_char_boundary(range.start));
                runs.push(default_style.clone().to_run(range.start - ix));
            }
            debug_assert!(text.is_char_boundary(range.end));
            runs.push(
                default_style
                    .clone()
                    .highlight(highlight)
                    .to_run(range.len()),
            );
            ix = range.end;
        }
        if ix < text.len() {
            runs.push(default_style.to_run(text.len() - ix));
        }
        runs
    }

    /// Override the font family for specific byte ranges of the text.
    ///
    /// This is resolved lazily at layout time, so the overrides are applied
    /// on top of the inherited text style from the parent element.
    /// Can be combined with [`with_highlights`](Self::with_highlights).
    ///
    /// The overrides must be sorted by range start and non-overlapping.
    /// Each override range must fall on character boundaries.
    pub fn with_font_family_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>,
    ) -> Self {
        self.delayed_font_family_overrides = Some(
            overrides
                .into_iter()
                .inspect(|(range, _)| {
                    debug_assert!(self.text.is_char_boundary(range.start));
                    debug_assert!(self.text.is_char_boundary(range.end));
                })
                .collect(),
        );
        self
    }

    fn apply_font_family_overrides(
        runs: &mut [TextRun],
        overrides: &[(Range<usize>, SharedString)],
    ) {
        let mut byte_offset = 0;
        let mut override_idx = 0;
        for run in runs.iter_mut() {
            let run_end = byte_offset + run.len;
            while override_idx < overrides.len() && overrides[override_idx].0.end <= byte_offset {
                override_idx += 1;
            }
            if override_idx < overrides.len() {
                let (ref range, ref family) = overrides[override_idx];
                if byte_offset >= range.start && run_end <= range.end {
                    run.font.family = family.clone();
                }
            }
            byte_offset = run_end;
        }
    }

    /// Set the text runs for this piece of text.
    pub fn with_runs(mut self, runs: Vec<TextRun>) -> Self {
        let mut text = &*self.text;
        for run in &runs {
            text = text.get(run.len..).unwrap_or_else(|| {
                #[cfg(debug_assertions)]
                panic!("invalid text run. Text: '{text}', run: {run:?}");
                #[cfg(not(debug_assertions))]
                panic!("invalid text run");
            });
        }
        assert!(text.is_empty(), "invalid text run");
        self.runs = Some(runs);
        self
    }
}

impl Element for StyledText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let font_family_overrides = self.delayed_font_family_overrides.take();
        let mut runs = self.runs.take().or_else(|| {
            self.delayed_highlights.take().map(|delayed_highlights| {
                Self::compute_runs(&self.text, &window.text_style(), delayed_highlights)
            })
        });

        if let Some(ref overrides) = font_family_overrides {
            let runs =
                runs.get_or_insert_with(|| vec![window.text_style().to_run(self.text.len())]);
            Self::apply_font_family_overrides(runs, overrides);
        }

        let layout_id = self.layout.layout(self.text.clone(), runs, window, cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.layout.prepaint(bounds, &self.text, window, cx)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.layout.paint(&self.text, window, cx)
    }
}

/// The Layout for TextElement. This can be used to map indices to pixels and vice versa.
#[derive(Default, Clone)]
pub struct TextLayout(Rc<RefCell<Option<TextLayoutInner>>>);

#[derive(Clone, Copy)]
enum TextPaintPass {
    All,
    Background,
    Foreground,
}

struct TextLayoutInner {
    len: usize,
    lines: SmallVec<[WrappedLine; 1]>,
    /// Set when a registered [`crate::TextLayoutProvider`] laid out the text;
    /// `lines` is then empty.
    provided: Option<Provided>,
    line_height: Pixels,
    wrap_width: Option<Pixels>,
    truncate_width: Option<Pixels>,
    size: Option<Size<Pixels>>,
    bounds: Option<Bounds<Pixels>>,
}

/// A provider's layout and the text it laid out.
struct Provided {
    text: SharedString,
    layout: Box<dyn ProvidedTextLayout>,
}

/// What a text element's size depends on, and where its measurement is stored for
/// painting.
pub(crate) struct TextMeasure {
    text: SharedString,
    runs: Vec<TextRun>,
    text_style: TextStyle,
    font_size: Pixels,
    line_height: Pixels,
    scale_factor: f32,
    font_generation: usize,
    element_state: TextLayout,
}

impl TextMeasure {
    /// Takes over the lines `previous` measured, so a text element that hasn't changed
    /// since the last frame can paint without being measured again.
    fn reuse_measurement(&mut self, previous: &mut TextMeasure) -> bool {
        if self.text != previous.text
            || self.font_size != previous.font_size
            || self.line_height != previous.line_height
            || self.scale_factor != previous.scale_factor
            || self.font_generation != previous.font_generation
            || self.runs != previous.runs
            || self.text_style != previous.text_style
        {
            return false;
        }
        // Whoever holds the previous frame's layout, such as an element reading it in an
        // event handler, keeps it; otherwise it is moved rather than copied.
        let measured = if Rc::strong_count(&previous.element_state.0) == 1 {
            previous.element_state.0.borrow_mut().take()
        } else {
            previous
                .element_state
                .0
                .borrow()
                .as_ref()
                .map(TextLayoutInner::clone_measurement)
        };
        let Some(mut measured) = measured else {
            return false;
        };
        // Provider layouts are measured on the unkeyed path only (#583 D4).
        if measured.provided.is_some() {
            return false;
        }
        measured.bounds = None;
        *self.element_state.0.borrow_mut() = Some(measured);
        true
    }

    /// Measures the text. The size only depends on the measure's inputs and the space
    /// given, never on what was measured before.
    ///
    /// The final measurement's lines (`final_layout`, made after any sizing probes) are
    /// kept for painting, since Taffy may serve that measurement from its cache instead
    /// of measuring again, and a probe's lines would be painted in bounds that weren't
    /// computed from them.
    fn measure(
        &self,
        known_dimensions: Size<Option<Pixels>>,
        available_space: Size<crate::AvailableSpace>,
        final_layout: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Size<Pixels> {
        let Self {
            text,
            runs,
            text_style,
            font_size,
            line_height,
            element_state,
            ..
        } = self;
        let font_size = *font_size;
        let line_height = *line_height;
        let wrap_width = if text_style.white_space == WhiteSpace::Normal {
            known_dimensions.width.or(match available_space.width {
                crate::AvailableSpace::Definite(x) => Some(x),
                _ => None,
            })
        } else {
            None
        };

        let (truncate_width, truncation_affix, truncate_from) =
            if let Some(text_overflow) = text_style.text_overflow.clone() {
                let width = known_dimensions.width.or(match available_space.width {
                    crate::AvailableSpace::Definite(x) => match text_style.line_clamp {
                        Some(max_lines) => Some(x * max_lines),
                        None => Some(x),
                    },
                    _ => None,
                });

                match text_overflow {
                    TextOverflow::Truncate(s) => (width, s, TruncateFrom::End),
                    TextOverflow::TruncateStart(s) => (width, s, TruncateFrom::Start),
                    TextOverflow::TruncateMiddle(s) => (width, s, TruncateFrom::Middle),
                }
            } else {
                (None, "".into(), TruncateFrom::End)
            };

        if let Some(text_layout) = element_state.0.borrow().as_ref()
            && text_layout.provided.is_none()
            && let Some(size) = text_layout.size
            && wrap_width == text_layout.wrap_width
            && truncate_width == text_layout.truncate_width
        {
            return size;
        }

        let (text, runs) = if let Some(truncate_width) = truncate_width {
            // Taking a wrapper from the pool locks it twice and moves its
            // character width cache around, so only do it when truncating.
            let mut line_wrapper = cx.text_system().line_wrapper(text_style.font(), font_size);
            if let Some(max_lines) = text_style.line_clamp
                && let Some(wrap_width) = wrap_width
            {
                line_wrapper.truncate_wrapped_line(
                    text.clone(),
                    wrap_width,
                    max_lines,
                    &truncation_affix,
                    &runs,
                    truncate_from,
                )
            } else if let Some(unclipped) = window
                .text_system()
                .shape_text(text.clone(), font_size, &runs, None, None)
                .log_err()
                && unclipped
                    .iter()
                    .all(|line| line.size(line_height).width <= truncate_width)
            {
                // The truncation decision below sums per-character advances,
                // which overestimates the shaped width (no kerning), truncating
                // text that fits exactly in its measured width. Skip truncation
                // whenever the honestly-shaped text fits; the shaping result
                // comes from the line layout cache when the same text was
                // already measured untruncated this frame.
                (text.clone(), Cow::Borrowed(runs.as_slice()))
            } else {
                line_wrapper.truncate_line(
                    text.clone(),
                    truncate_width,
                    &truncation_affix,
                    &runs,
                    truncate_from,
                )
            }
        } else {
            (text.clone(), Cow::Borrowed(runs.as_slice()))
        };
        let len = text.len();

        // Text that fails to shape is measured as empty.
        let (lines, len) = window
            .text_system()
            .shape_text(
                text,
                font_size,
                &runs,
                wrap_width,            // Wrap if we know the width.
                text_style.line_clamp, // Limit the number of lines if line_clamp is set.
            )
            .log_err()
            .map(|lines| (lines, len))
            .unwrap_or_default();

        let mut size: Size<Pixels> = Size::default();
        for line in &lines {
            let line_size = line.size(line_height);
            size.height += line_size.height;
            size.width = size.width.max(line_size.width).ceil();
        }
        if final_layout || element_state.0.borrow().is_none() {
            element_state.0.borrow_mut().replace(TextLayoutInner {
                lines,
                provided: None,
                len,
                line_height,
                wrap_width,
                truncate_width,
                size: Some(size),
                bounds: None,
            });
        }
        size
    }
}

impl TextLayoutInner {
    fn clone_measurement(&self) -> Self {
        Self {
            len: self.len,
            lines: self
                .lines
                .iter()
                .map(|line| WrappedLine {
                    layout: line.layout.clone(),
                    text: line.text.clone(),
                    decoration_runs: line.decoration_runs.clone(),
                })
                .collect(),
            provided: None,
            line_height: self.line_height,
            wrap_width: self.wrap_width,
            truncate_width: self.truncate_width,
            size: self.size,
            bounds: None,
        }
    }
}

impl TextLayout {
    fn layout(
        &self,
        text: SharedString,
        runs: Option<Vec<TextRun>>,
        window: &mut Window,
        cx: &mut App,
    ) -> LayoutId {
        let measurement = self.measurement(text, runs, window);
        let Some(provider) = cx.text_layout_provider() else {
            return window.request_keyed_measure(
                &crate::Style::default(),
                measurement,
                TextMeasure::reuse_measurement,
                TextMeasure::measure,
            );
        };
        // Provider text stays on the unkeyed path (#583 D4): the provider and its own
        // state (such as a direction policy) are not part of the key, and a provided
        // layout can't be cloned into the next frame.
        let request = TextLayoutRequest {
            text: measurement.text.clone(),
            runs: measurement.runs.as_slice().into(),
            font_size: measurement.font_size,
            line_height: measurement.line_height,
            white_space: measurement.text_style.white_space,
            overflow_wrap: measurement.text_style.overflow_wrap,
            text_overflow: measurement.text_style.text_overflow.clone(),
            line_clamp: measurement.text_style.line_clamp,
            text_align: measurement.text_style.text_align,
        };
        window.request_unkeyed_measure(
            &crate::Style::default(),
            move |known_dimensions, available_space, final_layout, window, cx| {
                if let Some(layout) =
                    provider.measure(&request, known_dimensions, available_space, window, cx)
                {
                    let size = layout.size();
                    measurement
                        .element_state
                        .0
                        .borrow_mut()
                        .replace(TextLayoutInner {
                            len: request.text.len(),
                            lines: Default::default(),
                            provided: Some(Provided {
                                text: request.text.clone(),
                                layout,
                            }),
                            line_height: measurement.line_height,
                            wrap_width: None,
                            truncate_width: None,
                            size: Some(size),
                            bounds: None,
                        });
                    return size;
                }
                measurement.measure(known_dimensions, available_space, final_layout, window, cx)
            },
        )
    }

    fn measurement(
        &self,
        text: SharedString,
        runs: Option<Vec<TextRun>>,
        window: &Window,
    ) -> TextMeasure {
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.pixel_snap(
            text_style
                .line_height
                .to_pixels(font_size.into(), window.rem_size()),
        );

        let runs = if let Some(runs) = runs {
            runs
        } else {
            vec![text_style.to_run(text.len())]
        };
        TextMeasure {
            text,
            runs,
            text_style,
            font_size,
            line_height,
            scale_factor: window.scale_factor(),
            font_generation: window.text_system().font_generation(),
            element_state: self.clone(),
        }
    }

    fn prepaint(&self, bounds: Bounds<Pixels>, text: &str, window: &mut Window, cx: &mut App) {
        let mut element_state = self.0.borrow_mut();
        let element_state = element_state
            .as_mut()
            .with_context(|| format!("measurement has not been performed on {text}"))
            .unwrap();
        element_state.bounds = Some(bounds);
        if let Some(provided) = &mut element_state.provided {
            provided.layout.prepaint(bounds, window, cx);
        }
    }

    fn paint(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.paint_lines(TextPaintPass::All, window, cx)
            .with_context(|| format!("failed to paint {text}"))
            .unwrap();
    }

    /// Paints the backgrounds of the text runs without the glyphs, so that callers can paint
    /// content, such as highlights, between the backgrounds and the text. Follow it with
    /// [`Self::paint_foreground`] to paint the glyphs.
    pub fn paint_background(&self, window: &mut Window, cx: &mut App) -> anyhow::Result<()> {
        self.paint_lines(TextPaintPass::Background, window, cx)
    }

    /// Paints the glyphs and decorations of the text without the run backgrounds.
    pub fn paint_foreground(&self, window: &mut Window, cx: &mut App) -> anyhow::Result<()> {
        self.paint_lines(TextPaintPass::Foreground, window, cx)
    }

    fn paint_lines(
        &self,
        pass: TextPaintPass,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .context("measurement has not been performed")?;
        let bounds = element_state
            .bounds
            .context("prepaint has not been performed")?;

        if let Some(provided) = &element_state.provided {
            if matches!(pass, TextPaintPass::All | TextPaintPass::Background) {
                provided
                    .layout
                    .paint_background(bounds.origin, window, cx)
                    .log_err();
            }
            if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground) {
                provided
                    .layout
                    .paint_foreground(bounds.origin, window, cx)
                    .log_err();
            }
            return Ok(());
        }

        let line_height = element_state.line_height;
        let mut line_origin = bounds.origin;
        let text_style = window.text_style();
        for line in &element_state.lines {
            if matches!(pass, TextPaintPass::All | TextPaintPass::Background) {
                line.paint_background(
                    line_origin,
                    line_height,
                    text_style.text_align,
                    Some(bounds),
                    window,
                    cx,
                )
                .log_err();
            }
            if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground) {
                line.paint(
                    line_origin,
                    line_height,
                    text_style.text_align,
                    Some(bounds),
                    window,
                    cx,
                )
                .log_err();
            }
            line_origin.y += line.size(line_height).height;
        }
        Ok(())
    }

    /// Get the byte index into the input of the pixel position.
    pub fn index_for_position(&self, position: Point<Pixels>) -> Result<usize, usize> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        let bounds = element_state
            .bounds
            .expect("prepaint has not been performed");

        if let Some(provided) = &element_state.provided {
            return provided.layout.index_for_position(position - bounds.origin);
        }

        if position.y < bounds.top() {
            return Err(0);
        }

        let line_height = element_state.line_height;
        let mut line_origin = bounds.origin;
        let mut line_start_ix = 0;
        for line in &element_state.lines {
            let line_bottom = line_origin.y + line.size(line_height).height;
            if position.y > line_bottom {
                line_origin.y = line_bottom;
                line_start_ix += line.len() + 1;
            } else {
                let position_within_line = position - line_origin;
                match line.index_for_position(position_within_line, line_height) {
                    Ok(index_within_line) => return Ok(line_start_ix + index_within_line),
                    Err(index_within_line) => return Err(line_start_ix + index_within_line),
                }
            }
        }

        Err(line_start_ix.saturating_sub(1))
    }

    /// Query visible selection fragments in window coordinates. Takes an ordered
    /// UTF-8 byte range into the original text. Returns `None` before prepaint,
    /// for invalid ranges, or when the active layout does not support selection.
    pub fn selection_for_range(&self, range: Range<usize>) -> Option<crate::TextSelection> {
        let state = self.0.borrow();
        let state = state.as_ref()?;
        let origin = state.bounds?.origin;
        let provided = state.provided.as_ref()?;
        provided.text.get(range.clone())?;
        let mut selection = provided.layout.selection_for_range(range)?;
        for rect in &mut selection.bounds {
            rect.origin += origin;
        }
        Some(selection)
    }

    /// Get the pixel position for the given byte index.
    pub fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        let bounds = element_state
            .bounds
            .expect("prepaint has not been performed");
        if let Some(provided) = &element_state.provided {
            return Some(bounds.origin + provided.layout.position_for_index(index)?);
        }
        let line_height = element_state.line_height;

        let mut line_origin = bounds.origin;
        let mut line_start_ix = 0;

        for line in &element_state.lines {
            let line_end_ix = line_start_ix + line.len();
            if index < line_start_ix {
                break;
            } else if index > line_end_ix {
                line_origin.y += line.size(line_height).height;
                line_start_ix = line_end_ix + 1;
                continue;
            } else {
                let ix_within_line = index - line_start_ix;
                return Some(line_origin + line.position_for_index(ix_within_line, line_height)?);
            }
        }

        None
    }

    /// Retrieve the layout for the line containing the given byte index.
    ///
    /// Returns `None` when a [`crate::TextLayoutProvider`] laid out the text,
    /// since it has no flat lines; use [`Self::position_for_index`] instead.
    pub fn line_layout_for_index(&self, index: usize) -> Option<Arc<WrappedLineLayout>> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        let mut line_start_ix = 0;

        for line in &element_state.lines {
            let line_end_ix = line_start_ix + line.len();
            if index < line_start_ix {
                break;
            } else if index > line_end_ix {
                line_start_ix = line_end_ix + 1;
                continue;
            } else {
                return Some(line.layout.clone());
            }
        }

        None
    }

    /// Retrieve all line layouts in source order.
    ///
    /// Empty when a [`crate::TextLayoutProvider`] laid out the text, since it
    /// has no flat lines.
    pub fn line_layouts(&self) -> SmallVec<[Arc<WrappedLineLayout>; 1]> {
        self.0
            .borrow()
            .as_ref()
            .expect("measurement has not been performed")
            .lines
            .iter()
            .map(|line| line.layout.clone())
            .collect()
    }

    /// The bounds of this layout.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().as_ref().unwrap().bounds.unwrap()
    }

    /// The line height for this layout.
    pub fn line_height(&self) -> Pixels {
        self.0.borrow().as_ref().unwrap().line_height
    }

    /// The UTF-8 length of the underlying text.
    pub fn len(&self) -> usize {
        self.0.borrow().as_ref().unwrap().len
    }

    /// The text for this layout. With a [`crate::TextLayoutProvider`], this is
    /// the element's full text, including any part hidden by truncation.
    pub fn text(&self) -> String {
        let element_state = self.0.borrow();
        let element_state = element_state.as_ref().unwrap();
        if let Some(provided) = &element_state.provided {
            return provided.text.to_string();
        }
        element_state.lines.iter().map(|s| &s.text).join("\n")
    }

    /// The text for this layout (with soft-wraps as newlines)
    pub fn wrapped_text(&self) -> String {
        if let Some(provided) = &self.0.borrow().as_ref().unwrap().provided {
            return provided.layout.wrapped_text();
        }
        let mut accumulator = String::new();

        for wrapped in self.0.borrow().as_ref().unwrap().lines.iter() {
            push_wrapped_line(&mut accumulator, &wrapped.text, wrapped.layout.soft_wrap_offsets());
            accumulator.push('\n');
        }
        // Remove trailing newline
        accumulator.pop();
        accumulator
    }
}

/// Append `text` with a newline at each soft-wrap boundary byte index.
///
/// Sort and deduplicate offsets defensively for layouts supplied by callers.
/// Indices that aren't character boundaries inside the text are skipped.
fn push_wrapped_line(
    accumulator: &mut String,
    text: &str,
    boundaries: impl Iterator<Item = usize>,
) {
    let mut boundaries: SmallVec<[usize; 8]> = boundaries
        .filter(|index| *index > 0 && *index < text.len() && text.is_char_boundary(*index))
        .collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut seen = 0;
    for index in boundaries {
        accumulator.push_str(&text[seen..index]);
        accumulator.push('\n');
        seen = index;
    }
    accumulator.push_str(&text[seen..]);
}

/// A text element that can be interacted with.
pub struct InteractiveText {
    element_id: ElementId,
    text: StyledText,
    click_listener:
        Option<Box<dyn Fn(&[Range<usize>], InteractiveTextClickEvent, &mut Window, &mut App)>>,
    hover_listener: Option<Box<dyn Fn(Option<usize>, MouseMoveEvent, &mut Window, &mut App)>>,
    tooltip_builder: Option<Rc<dyn Fn(usize, &mut Window, &mut App) -> Option<AnyView>>>,
    tooltip_id: Option<TooltipId>,
    clickable_ranges: Vec<Range<usize>>,
}

struct InteractiveTextClickEvent {
    mouse_down_index: usize,
    mouse_up_index: usize,
}

#[doc(hidden)]
#[derive(Default)]
pub struct InteractiveTextState {
    mouse_down_index: Rc<Cell<Option<usize>>>,
    hovered_index: Rc<Cell<Option<usize>>>,
    active_tooltip: Rc<RefCell<Option<ActiveTooltip>>>,
    long_press_tooltip_active: Rc<Cell<bool>>,
}

/// InteractiveTest is a wrapper around StyledText that adds mouse interactions.
impl InteractiveText {
    /// Creates a new InteractiveText from the given text.
    pub fn new(id: impl Into<ElementId>, text: StyledText) -> Self {
        Self {
            element_id: id.into(),
            text,
            click_listener: None,
            hover_listener: None,
            tooltip_builder: None,
            tooltip_id: None,
            clickable_ranges: Vec::new(),
        }
    }

    /// on_click is called when the user clicks on one of the given ranges, passing the index of
    /// the clicked range.
    pub fn on_click(
        mut self,
        ranges: Vec<Range<usize>>,
        listener: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.click_listener = Some(Box::new(move |ranges, event, window, cx| {
            for (range_ix, range) in ranges.iter().enumerate() {
                if range.contains(&event.mouse_down_index) && range.contains(&event.mouse_up_index)
                {
                    listener(range_ix, window, cx);
                }
            }
        }));
        self.clickable_ranges = ranges;
        self
    }

    /// on_hover is called when the mouse moves over a character within the text, passing the
    /// index of the hovered character, or None if the mouse leaves the text.
    pub fn on_hover(
        mut self,
        listener: impl Fn(Option<usize>, MouseMoveEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.hover_listener = Some(Box::new(listener));
        self
    }

    /// tooltip lets you specify a tooltip for a given character index in the string.
    pub fn tooltip(
        mut self,
        builder: impl Fn(usize, &mut Window, &mut App) -> Option<AnyView> + 'static,
    ) -> Self {
        self.tooltip_builder = Some(Rc::new(builder));
        self
    }
}

impl Element for InteractiveText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.element_id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        Some(accesskit::Role::Label)
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_value(self.text.text.to_string());
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        window.with_optional_element_state::<InteractiveTextState, _>(
            global_id,
            |interactive_state, window| {
                let mut interactive_state = interactive_state
                    .map(|interactive_state| interactive_state.unwrap_or_default());

                if let Some(interactive_state) = interactive_state.as_mut() {
                    if self.tooltip_builder.is_some() {
                        self.tooltip_id =
                            set_tooltip_on_window(&interactive_state.active_tooltip, window);
                    } else {
                        // If there is no longer a tooltip builder, remove the active tooltip.
                        interactive_state.long_press_tooltip_active.set(false);
                        interactive_state.active_tooltip.take();
                    }
                }

                self.text
                    .prepaint(None, inspector_id, bounds, state, window, cx);
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                (hitbox, interactive_state)
            },
        )
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let current_view = window.current_view();
        let text_layout = self.text.layout().clone();
        window.with_element_state::<InteractiveTextState, _>(
            global_id.unwrap(),
            |interactive_state, window| {
                let interactive_state = interactive_state.unwrap_or_default();
                if let Some(click_listener) = self.click_listener.take() {
                    let mouse_position = window.mouse_position();
                    if let Ok(ix) = text_layout.index_for_position(mouse_position)
                        && self
                            .clickable_ranges
                            .iter()
                            .any(|range| range.contains(&ix))
                    {
                        window.set_cursor_style(crate::CursorStyle::PointingHand, hitbox)
                    }

                    let text_layout = text_layout.clone();
                    let mouse_down = interactive_state.mouse_down_index.clone();
                    if let Some(mouse_down_index) = mouse_down.get() {
                        let hitbox = hitbox.clone();
                        let clickable_ranges = mem::take(&mut self.clickable_ranges);
                        window.on_mouse_event(
                            move |event: &MouseUpEvent, phase, window: &mut Window, cx| {
                                if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                                    if let Ok(mouse_up_index) =
                                        text_layout.index_for_position(event.position)
                                    {
                                        click_listener(
                                            &clickable_ranges,
                                            InteractiveTextClickEvent {
                                                mouse_down_index,
                                                mouse_up_index,
                                            },
                                            window,
                                            cx,
                                        )
                                    }

                                    mouse_down.take();
                                    window.refresh();
                                }
                            },
                        );
                    } else {
                        let hitbox = hitbox.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
                            if phase == DispatchPhase::Bubble
                                && hitbox.is_hovered(window)
                                && let Ok(mouse_down_index) =
                                    text_layout.index_for_position(event.position)
                            {
                                mouse_down.set(Some(mouse_down_index));
                                window.refresh();
                            }
                        });
                    }
                }

                window.on_mouse_event({
                    let hover_listener = self.hover_listener.take();
                    let hitbox = hitbox.clone();
                    let text_layout = text_layout.clone();
                    let hovered_index = interactive_state.hovered_index.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                            let current = hovered_index.get();
                            let updated = text_layout.index_for_position(event.position).ok();
                            if current != updated {
                                hovered_index.set(updated);
                                if let Some(hover_listener) = hover_listener.as_ref() {
                                    hover_listener(updated, event.clone(), window, cx);
                                }
                                cx.notify(current_view);
                            }
                        }
                    }
                });

                if let Some(tooltip_builder) = self.tooltip_builder.clone() {
                    let active_tooltip = interactive_state.active_tooltip.clone();
                    let build_tooltip = Rc::new({
                        let tooltip_is_hoverable = false;
                        let text_layout = text_layout.clone();
                        move |window: &mut Window, cx: &mut App| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .ok()
                                .and_then(|position| tooltip_builder(position, window, cx))
                                .map(|view| (view, tooltip_is_hoverable))
                        }
                    });

                    // Use bounds instead of testing hitbox since this is called during prepaint.
                    let check_is_hovered_during_prepaint = Rc::new({
                        let source_bounds = hitbox.bounds;
                        let text_layout = text_layout.clone();
                        let pending_mouse_down = interactive_state.mouse_down_index.clone();
                        move |window: &Window| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .is_ok()
                                && source_bounds.contains(&window.mouse_position())
                                && pending_mouse_down.get().is_none()
                        }
                    });

                    let check_is_hovered = Rc::new({
                        let hitbox = hitbox.clone();
                        let text_layout = text_layout.clone();
                        let pending_mouse_down = interactive_state.mouse_down_index.clone();
                        move |window: &Window| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .is_ok()
                                && hitbox.is_hovered(window)
                                && pending_mouse_down.get().is_none()
                        }
                    });

                    register_tooltip_mouse_handlers(
                        &active_tooltip,
                        self.tooltip_id,
                        build_tooltip,
                        check_is_hovered,
                        check_is_hovered_during_prepaint,
                        interactive_state.long_press_tooltip_active.clone(),
                        None,
                        window,
                    );
                }

                self.text
                    .paint(None, inspector_id, bounds, &mut (), &mut (), window, cx);

                ((), interactive_state)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[crate::test]
    fn text_measurement_depends_only_on_its_inputs(cx: &mut crate::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let text = SharedString::from("Several words that wrap in a narrow parent");
            let narrow = Size {
                width: crate::AvailableSpace::Definite(crate::px(60.)),
                height: crate::AvailableSpace::MaxContent,
            };
            let wide = Size {
                width: crate::AvailableSpace::Definite(crate::px(2000.)),
                ..narrow
            };
            let unconstrained = Size {
                width: crate::AvailableSpace::MaxContent,
                ..narrow
            };
            // The height of the lines a layout would paint.
            let painted_height = |layout: &TextLayout| {
                layout.0.borrow().as_ref().map(|measured| {
                    measured
                        .lines
                        .iter()
                        .map(|line| line.size(measured.line_height).height)
                        .sum::<Pixels>()
                })
            };
            let fresh_size =
                |space: Size<crate::AvailableSpace>, window: &mut Window, cx: &mut App| {
                    TextLayout::default()
                        .measurement(text.clone(), None, window)
                        .measure(Size::default(), space, false, window, cx)
                };

            let layout = TextLayout::default();
            let mut measure = layout.measurement(text.clone(), None, window);
            let narrow_size = measure.measure(Size::default(), narrow, true, window, cx);
            // An unconstrained probe measures the unwrapped text, rather than answering
            // with the size of whatever was measured before it.
            let unconstrained_size =
                measure.measure(Size::default(), unconstrained, false, window, cx);
            assert_eq!(unconstrained_size, fresh_size(unconstrained, window, cx));
            assert!(unconstrained_size.width > narrow_size.width);
            assert!(unconstrained_size.height < narrow_size.height);

            // Probes don't replace the lines kept for painting; the final measurement does.
            assert_eq!(painted_height(&layout), Some(narrow_size.height));
            let wide_size = measure.measure(Size::default(), wide, false, window, cx);
            assert!(wide_size.height < narrow_size.height);
            assert_eq!(painted_height(&layout), Some(narrow_size.height));
            measure.measure(Size::default(), wide, true, window, cx);
            assert_eq!(painted_height(&layout), Some(wide_size.height));

            // A measure with the same inputs takes over the lines, and measures the same
            // as one measuring from scratch.
            let next_layout = TextLayout::default();
            let mut next = next_layout.measurement(text.clone(), None, window);
            assert!(next.reuse_measurement(&mut measure));
            assert_eq!(painted_height(&next_layout), Some(wide_size.height));
            for space in [narrow, wide, unconstrained] {
                assert_eq!(
                    next.measure(Size::default(), space, false, window, cx),
                    fresh_size(space, window, cx)
                );
            }

            let mut changed = TextLayout::default().measurement("Other text".into(), None, window);
            assert!(!changed.reuse_measurement(&mut next));
        });
    }

    #[test]
    fn test_into_element_for() {
        use crate::{ParentElement as _, SharedString, div};
        use std::borrow::Cow;

        let _ = div().child("static str");
        let _ = div().child("String".to_string());
        let _ = div().child(Cow::Borrowed("Cow"));
        let _ = div().child(SharedString::from("SharedString"));
    }

    #[test]
    fn text_macro_id() {
        // one call to `text!` = one id
        fn make_text_stable_id(happy: bool) -> Text {
            text!(if happy { "happy" } else { "sad" })
        }

        // two calls to `text!` = two ids
        fn make_text_unstable_id(happy: bool) -> Text {
            if happy { text!("happy") } else { text!("sad") }
        }

        assert_eq!(make_text_stable_id(false).id, make_text_stable_id(true).id);
        assert_ne!(
            make_text_unstable_id(false).id,
            make_text_unstable_id(true).id
        );
    }

    #[test]
    fn wrapped_line_takes_boundaries_in_text_order() {
        let wrapped = |text: &str, boundaries: &[usize]| {
            let mut out = String::new();
            super::push_wrapped_line(&mut out, text, boundaries.iter().copied());
            out
        };
        // Left to right: boundaries already in text order.
        assert_eq!(wrapped("aaa bbb ccc", &[4, 8]), "aaa \nbbb \nccc");
        // Right to left: painted order runs backwards through the text.
        let hebrew = "אחת שתיים שלוש";
        let (second, third) = (hebrew.find("שתיים").unwrap(), hebrew.find("שלוש").unwrap());
        assert_eq!(wrapped(hebrew, &[third, second]), "אחת \nשתיים \nשלוש");
        // Out-of-range, duplicate, edge and mid-character indices are ignored.
        assert_eq!(wrapped("ab", &[0, 2, 9]), "ab");
        assert_eq!(wrapped("aaa bbb", &[4, 4]), "aaa \nbbb");
        assert_eq!(wrapped("éa", &[1]), "éa");
        assert_eq!(wrapped("", &[]), "");
    }

    mod provider {
        use crate::{
            self as gpui, App, AppContext as _, AvailableSpace, Bounds, Context, IntoElement,
            ParentElement as _, Pixels, Point, ProvidedTextLayout, Render, Size, Styled as _,
            StyledText, TestAppContext, TextLayoutProvider, TextLayoutRequest, TextOverflow,
            Window, div, point, px, size,
        };
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };

        const ADVANCE: f32 = 10.;
        const HEIGHT: f32 = 20.;

        /// Lays every character out 10px wide on one 20px line, except text
        /// "flat", which it leaves to GPUI's flat lines.
        #[derive(Default)]
        struct Fake {
            request: RefCell<Option<TextLayoutRequest>>,
            prepaints: Rc<RefCell<Vec<Bounds<Pixels>>>>,
            painted: Rc<Cell<(bool, bool)>>,
        }

        struct FakeLayout {
            len: usize,
            prepaints: Rc<RefCell<Vec<Bounds<Pixels>>>>,
            painted: Rc<Cell<(bool, bool)>>,
        }

        impl TextLayoutProvider for Fake {
            fn measure(
                &self,
                request: &TextLayoutRequest,
                _: Size<Option<Pixels>>,
                _: Size<AvailableSpace>,
                _: &mut Window,
                _: &mut App,
            ) -> Option<Box<dyn ProvidedTextLayout>> {
                self.request.replace(Some(request.clone()));
                (request.text.as_ref() != "flat").then(|| {
                    Box::new(FakeLayout {
                        len: request.text.len(),
                        prepaints: self.prepaints.clone(),
                        painted: self.painted.clone(),
                    }) as Box<dyn ProvidedTextLayout>
                })
            }
        }

        impl ProvidedTextLayout for FakeLayout {
            fn size(&self) -> Size<Pixels> {
                size(px(self.len as f32 * ADVANCE), px(HEIGHT))
            }
            fn prepaint(&mut self, bounds: Bounds<Pixels>, _: &mut Window, _: &mut App) {
                self.prepaints.borrow_mut().push(bounds);
            }
            fn paint_background(
                &self,
                _: Point<Pixels>,
                _: &mut Window,
                _: &mut App,
            ) -> anyhow::Result<()> {
                self.painted.set((true, self.painted.get().1));
                Ok(())
            }
            fn paint_foreground(
                &self,
                _: Point<Pixels>,
                _: &mut Window,
                _: &mut App,
            ) -> anyhow::Result<()> {
                self.painted.set((self.painted.get().0, true));
                Ok(())
            }
            fn index_for_position(&self, position: Point<Pixels>) -> Result<usize, usize> {
                let index = (f32::from(position.x) / ADVANCE).floor().max(0.) as usize;
                if index < self.len && position.y >= px(0.) && position.y < px(HEIGHT) {
                    Ok(index)
                } else {
                    Err(index.min(self.len))
                }
            }
            fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
                (index <= self.len).then(|| point(px(index as f32 * ADVANCE), px(0.)))
            }
            fn wrapped_text(&self) -> String {
                "provided".into()
            }
        }

        /// Draws `text` in a styled parent at (5, 7) and returns its layout.
        fn draw(cx: &mut TestAppContext, text: &'static str) -> super::TextLayout {
            let cx = cx.add_empty_window();
            let element = StyledText::new(text);
            let layout = element.layout().clone();
            assert!(layout.selection_for_range(0..0).is_none());
            cx.draw(point(px(5.), px(7.)), size(px(300.), px(100.)), |_, _| {
                div()
                    .flex()
                    .items_start()
                    .text_size(px(16.))
                    .line_clamp(2)
                    .text_ellipsis()
                    .overflow_wrap_anywhere()
                    .child(element)
            });
            layout
        }

        #[gpui::test]
        fn provider_lays_out_measures_paints_and_answers_geometry(cx: &mut TestAppContext) {
            let fake = Rc::new(Fake::default());
            cx.update(|cx| cx.set_text_layout_provider(fake.clone()));
            let layout = draw(cx, "hello");

            let bounds = layout.bounds();
            assert_eq!(bounds.origin, point(px(5.), px(7.)));
            assert_eq!(bounds.size, size(px(50.), px(20.)));
            assert_eq!(fake.prepaints.borrow().last(), Some(&bounds));
            assert_eq!(fake.painted.get(), (true, true));

            let request = fake.request.borrow().clone().unwrap();
            assert_eq!(request.text.as_ref(), "hello");
            assert_eq!(request.runs.iter().map(|run| run.len).sum::<usize>(), 5);
            assert_eq!(request.font_size, px(16.));
            assert_eq!(request.line_clamp, Some(2));
            assert_eq!(request.overflow_wrap, crate::OverflowWrap::Anywhere);
            assert!(matches!(
                request.text_overflow,
                Some(TextOverflow::Truncate(_))
            ));

            assert_eq!(layout.position_for_index(3), Some(point(px(35.), px(7.))));
            assert_eq!(layout.index_for_position(point(px(30.), px(10.))), Ok(2));
            assert_eq!(layout.index_for_position(point(px(500.), px(10.))), Err(5));
            assert!(layout.line_layouts().is_empty());
            assert!(layout.line_layout_for_index(0).is_none());
            assert_eq!(layout.wrapped_text(), "provided");
            assert_eq!(layout.text(), "hello");
            assert_eq!(layout.len(), 5);
            assert!(layout.selection_for_range(0..5).is_none());
        }

        #[gpui::test]
        fn declined_or_cleared_provider_keeps_flat_lines(cx: &mut TestAppContext) {
            let fake = Rc::new(Fake::default());
            cx.update(|cx| cx.set_text_layout_provider(fake.clone()));
            let layout = draw(cx, "flat");
            assert!(fake.request.borrow().is_some(), "provider was asked");
            assert_eq!(layout.line_layouts().len(), 1);
            assert_eq!(layout.wrapped_text(), "flat");
            assert!(layout.selection_for_range(0..4).is_none());

            cx.update(|cx| cx.clear_text_layout_provider());
            fake.request.replace(None);
            let layout = draw(cx, "hello");
            assert!(fake.request.borrow().is_none(), "provider no longer asked");
            assert_eq!(layout.line_layouts().len(), 1);
            assert_eq!(layout.text(), "hello");
        }

        /// Lays every character out like [`Fake`], but puts index 0 at the
        /// right edge while `rtl` is set, as a base-direction policy would.
        /// `rtl` is provider-side state that the request doesn't carry.
        #[derive(Default)]
        struct Directional {
            rtl: Cell<bool>,
        }

        struct DirectionalLayout {
            len: usize,
            rtl: bool,
        }

        impl TextLayoutProvider for Directional {
            fn measure(
                &self,
                request: &TextLayoutRequest,
                _: Size<Option<Pixels>>,
                _: Size<AvailableSpace>,
                _: &mut Window,
                _: &mut App,
            ) -> Option<Box<dyn ProvidedTextLayout>> {
                Some(Box::new(DirectionalLayout {
                    len: request.text.len(),
                    rtl: self.rtl.get(),
                }))
            }
        }

        impl ProvidedTextLayout for DirectionalLayout {
            fn size(&self) -> Size<Pixels> {
                size(px(self.len as f32 * ADVANCE), px(HEIGHT))
            }
            fn prepaint(&mut self, _: Bounds<Pixels>, _: &mut Window, _: &mut App) {}
            fn paint_background(
                &self,
                _: Point<Pixels>,
                _: &mut Window,
                _: &mut App,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            fn paint_foreground(
                &self,
                _: Point<Pixels>,
                _: &mut Window,
                _: &mut App,
            ) -> anyhow::Result<()> {
                Ok(())
            }
            fn index_for_position(&self, _: Point<Pixels>) -> Result<usize, usize> {
                Err(0)
            }
            fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
                let index = index.min(self.len);
                let column = if self.rtl { self.len - index } else { index };
                Some(point(px(column as f32 * ADVANCE), px(0.)))
            }
            fn wrapped_text(&self) -> String {
                if self.rtl { "rtl" } else { "ltr" }.into()
            }
        }

        /// Renders the same `StyledText` text and style every frame and
        /// publishes that frame's layout.
        struct SameText {
            layout: Rc<RefCell<Option<super::TextLayout>>>,
        }

        impl Render for SameText {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let text = StyledText::new("hello");
                self.layout.replace(Some(text.layout().clone()));
                div().flex().items_start().text_size(px(16.)).child(text)
            }
        }

        /// Pins behaviour for the #583 port (upstream keyed measured-layout
        /// reuse, whose key omits the provider): in ONE window, with the same
        /// text and style every frame, installing, changing, clearing and
        /// reinstalling the provider each take effect on the next frame, and
        /// a layout clone held across frames neither panics nor leaks into
        /// later frames.
        #[gpui::test]
        fn provider_changes_apply_to_the_same_text_in_one_window(cx: &mut TestAppContext) {
            let current = Rc::new(RefCell::new(None));
            let window = cx.add_window({
                let layout = current.clone();
                move |_, _| SameText { layout }
            });
            let draw = |cx: &mut TestAppContext| -> super::TextLayout {
                cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
                current.borrow().clone().expect("rendered")
            };
            let assert_provided = |layout: &super::TextLayout, rtl: bool, frame: &str| {
                assert!(layout.line_layouts().is_empty(), "{frame}: provided");
                let expected = if rtl { "rtl" } else { "ltr" };
                assert_eq!(layout.wrapped_text(), expected, "{frame}");
                let bounds = layout.bounds();
                assert_eq!(bounds.size, size(px(50.), px(HEIGHT)), "{frame}");
                let start = layout.position_for_index(0).unwrap();
                let edge = if rtl { bounds.right() } else { bounds.left() };
                assert_eq!(start, point(edge, bounds.top()), "{frame}");
            };
            let assert_flat = |layout: &super::TextLayout, frame: &str| {
                assert_eq!(layout.line_layouts().len(), 1, "{frame}: flat lines");
                assert_eq!(layout.wrapped_text(), "hello", "{frame}");
                assert_eq!(layout.text(), "hello", "{frame}");
                let bounds = layout.bounds();
                assert_eq!(layout.position_for_index(0), Some(bounds.origin), "{frame}");
            };

            assert_flat(&draw(cx), "no provider");

            let provider = Rc::new(Directional::default());
            cx.update(|cx| cx.set_text_layout_provider(provider.clone()));
            let held = draw(cx);
            assert_provided(&held, false, "installed");

            // Provider-side state changes; text, style and provider don't.
            provider.rtl.set(true);
            assert_provided(&draw(cx), true, "direction toggled");

            cx.update(|cx| cx.clear_text_layout_provider());
            assert_flat(&draw(cx), "cleared");

            cx.update(|cx| cx.set_text_layout_provider(provider.clone()));
            assert_provided(&draw(cx), true, "reinstalled");

            provider.rtl.set(false);
            assert_provided(&draw(cx), false, "direction toggled back");

            provider.rtl.set(true);
            assert_provided(&draw(cx), true, "toggled while a clone is held");

            // Each render builds a fresh StyledText, so the held clone keeps
            // answering with the layout of the frame it came from.
            assert_provided(&held, false, "held clone");
            assert_eq!(held.text(), "hello");
            assert_eq!(held.len(), 5);
        }
    }
}
