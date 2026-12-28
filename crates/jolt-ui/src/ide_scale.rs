// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsUtils.kt
// - platform/platform-impl/src/com/intellij/ide/actions/IdeScaleTransformer.kt

//! The scale of the whole UI ("Zoom IDE").
//!
//! IntelliJ multiplies each size by it and rounds (`JBUI.scale`). Jolt's sizes stay as they are: the windows tell gpui a
//! larger screen scale and a smaller size, so that everything in them, their bounds included, is in the unscaled units.
//! Only what talks to the system itself has to convert, with [`to_screen`] and [`from_screen`].

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

use gpui::{App, Bounds, FocusHandle, Global, InputHandler, Pixels, Point, UTF16Selection, Window, px};

/// `IdeScaleTransformer.Settings`, in percent.
const SCALING_STEP: i32 = 10;
const PRESENTATION_MODE_MIN_SCALE: i32 = 50;
const PRESENTATION_MODE_MAX_SCALE: i32 = 400;
const IDE_SCALE_OPTIONS: &[i32] = &[70, 80, 90, 100, 110, 125, 150, 175, 200];
const PRESENTATION_MODE_SCALE_OPTIONS: &[i32] = &[100, 110, 125, 150, 175, 200, 225, 250, 275, 300];

/// `UISettings.ideScale`, `presentationModeIdeScale` and `presentationMode`; the scales in percent (`percentValue`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdeScale {
    pub ide: i32,
    pub presentation: i32,
    pub presentation_mode: bool,
}

impl Global for IdeScale {}

impl Default for IdeScale {
    fn default() -> Self {
        Self { ide: Self::default_of(false), presentation: Self::default_of(true), presentation_mode: false }
    }
}

impl IdeScale {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Takes effect in all windows once the app is done with what it is at.
    pub fn set(self, cx: &mut App) {
        cx.set_global(self);
        crate::fonts::detect_ui_fractional_metrics_again();
        let factor = self.current() as f32 / 100.;
        cx.spawn(async move |_| apply(factor)).detach();
    }

    /// Before there are windows.
    pub fn set_at_start(self, cx: &mut App) {
        cx.set_global(self);
        FACTOR.set(self.current() as f32 / 100.);
    }

    /// `currentIdeScale`.
    pub fn current(&self) -> i32 {
        if self.presentation_mode { self.presentation } else { self.ide }
    }

    pub fn with_current(mut self, scale: i32) -> Self {
        *(if self.presentation_mode { &mut self.presentation } else { &mut self.ide }) = scale;
        self
    }

    /// `currentDefaultScale`.
    pub fn current_default(&self) -> i32 {
        Self::default_of(self.presentation_mode)
    }

    fn default_of(presentation: bool) -> i32 {
        if presentation { 175 } else { 100 }
    }

    /// `currentScaleOptions`.
    pub fn options(&self) -> &'static [i32] {
        Self::options_of(self.presentation_mode)
    }

    pub fn options_of(presentation: bool) -> &'static [i32] {
        if presentation { PRESENTATION_MODE_SCALE_OPTIONS } else { IDE_SCALE_OPTIONS }
    }

    pub fn increased(&self) -> Option<i32> {
        self.shifted(true)
    }

    pub fn decreased(&self) -> Option<i32> {
        self.shifted(false)
    }

    /// `scaleWithIndexShift`.
    fn shifted(&self, is_next: bool) -> Option<i32> {
        let (scale, options, is_presentation) = (self.current(), self.options(), self.presentation_mode);
        let step = if is_next { SCALING_STEP } else { -SCALING_STEP };
        let (first, last) = (options[0], options[options.len() - 1]);
        // Those less than or equal to the scale.
        let below = options.iter().take_while(|option| **option <= scale).count();
        let result = if is_presentation && (scale <= first - SCALING_STEP || scale >= last + SCALING_STEP) {
            Some(scale + step)
        } else if let Some(nearest) = below.checked_sub(1).map(|index| options[index]) {
            match is_next {
                true => options.get(below).copied().or(is_presentation.then_some(scale + step)),
                false if nearest != scale => Some(nearest),
                false => below.checked_sub(2).map(|index| options[index]).or(is_presentation.then_some(scale + step)),
            }
        } else {
            is_next.then_some(first)
        };
        result.filter(|scale| !is_presentation || Self::is_in_presentation_range(*scale))
    }

    /// `validatePresentationModePercentScale`.
    pub fn is_in_presentation_range(scale: i32) -> bool {
        (PRESENTATION_MODE_MIN_SCALE..=PRESENTATION_MODE_MAX_SCALE).contains(&scale)
    }

    pub const PRESENTATION_RANGE: (i32, i32) = (PRESENTATION_MODE_MIN_SCALE, PRESENTATION_MODE_MAX_SCALE);

    /// `scaleFromPercentStringValue`.
    pub fn parse(text: &str) -> Option<i32> {
        let value: f32 = text.strip_suffix('%').unwrap_or(text).parse().ok()?;
        (value.fract() == 0. && value > 0.).then_some(value as i32)
    }
}

thread_local! {
    static FACTOR: Cell<f32> = const { Cell::new(1.) };
    static WINDOWS: RefCell<Vec<Weak<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
}

/// `UISettings.presentationMode`.
pub fn is_presentation_mode(cx: &App) -> bool {
    IdeScale::get(cx).presentation_mode
}

/// How many of the system's units one of Jolt's is.
pub fn factor() -> f32 {
    FACTOR.get()
}

/// Has a window call `rescaled` when the scale changes, for as long as it keeps it.
pub fn on_change(rescaled: &Rc<dyn Fn()>) {
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|window| window.strong_count() > 0);
        windows.push(Rc::downgrade(rescaled));
    });
}

fn apply(factor: f32) {
    if FACTOR.replace(factor) == factor {
        return;
    }
    let windows = WINDOWS.with_borrow(|windows| windows.iter().filter_map(Weak::upgrade).collect::<Vec<_>>());
    for rescaled in windows {
        rescaled();
    }
}

pub fn to_screen(at: Point<Pixels>) -> Point<Pixels> {
    at.map(|value| value * factor())
}

pub fn from_screen(at: Point<Pixels>) -> Point<Pixels> {
    at.map(|value| value / factor())
}

/// Where a window at `bounds` is on the screen, in the system's units: what is kept while the scale may change.
pub fn area_to_screen(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds.map(|value| value * factor())
}

pub fn area_from_screen(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    bounds.map(|value| value / factor())
}

/// The whole units of the system's that `bounds` touch, which is what a window can take. It is as high wherever it is: what
/// scrolls stops between units too.
pub fn whole_units(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let on_screen = area_to_screen(bounds);
    // Not a unit more for what the scaling leaves of a whole one.
    let (start, end) = (|value: Pixels| (value + px(0.01)).floor(), |value: Pixels| (value - px(0.01)).ceil());
    let from = on_screen.origin.map(start);
    let to = gpui::point(end(on_screen.right()), from.y + end(on_screen.size.height));
    area_from_screen(Bounds::from_corners(from, to))
}

/// [`Window::handle_input`]. The system asks the handler where the text is, for the list of an input method.
pub fn handle_input(window: &mut Window, focus: &FocusHandle, handler: impl InputHandler, cx: &App) {
    window.handle_input(focus, ScaledInput(handler), cx);
}

struct ScaledInput<H>(H);

impl<H: InputHandler> InputHandler for ScaledInput<H> {
    fn selected_text_range(&mut self, ignore_disabled_input: bool, window: &mut Window, cx: &mut App) -> Option<UTF16Selection> {
        self.0.selected_text_range(ignore_disabled_input, window, cx)
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.0.marked_text_range(window, cx)
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.0.text_for_range(range, adjusted, window, cx)
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut App) {
        self.0.replace_text_in_range(range, text, window, cx)
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.replace_and_mark_text_in_range(range, text, selected, window, cx)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.0.unmark_text(window, cx)
    }

    fn paste(&mut self, item: gpui::ClipboardItem, window: &mut Window, cx: &mut App) {
        self.0.paste(item, window, cx)
    }

    fn bounds_for_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.0.bounds_for_range(range, window, cx).map(|bounds| bounds.map(|value| value * factor()))
    }

    fn selection_bounds_for_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) -> Vec<Bounds<Pixels>> {
        let bounds = self.0.selection_bounds_for_range(range, window, cx);
        bounds.into_iter().map(|bounds| bounds.map(|value| value * factor())).collect()
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.0.character_index_for_point(from_screen(at), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps() {
        let ide = |scale| IdeScale { ide: scale, ..Default::default() };
        let all = |scale: IdeScale| (scale.decreased(), scale.increased());
        assert_eq!(all(ide(100)), (Some(90), Some(110)));
        assert_eq!(all(ide(70)), (None, Some(80)));
        assert_eq!(all(ide(200)), (Some(175), None));
        assert_eq!(all(ide(115)), (Some(110), Some(125)));
        assert_eq!(all(ide(60)), (None, Some(70)));
        let presentation = |scale| IdeScale { presentation: scale, presentation_mode: true, ..Default::default() };
        assert_eq!(all(presentation(100)), (Some(90), Some(110)));
        assert_eq!(all(presentation(300)), (Some(275), Some(310)));
        assert_eq!(all(presentation(320)), (Some(310), Some(330)));
        assert_eq!(all(presentation(400)), (Some(390), None));
        assert_eq!(all(presentation(50)), (None, Some(60)));
        assert_eq!(all(presentation(95)), (None, Some(100)));
    }

    #[test]
    fn percent() {
        assert_eq!(IdeScale::parse("125%"), Some(125));
        assert_eq!(IdeScale::parse("90"), Some(90));
        assert_eq!(IdeScale::parse("90.5%"), None);
        assert_eq!(IdeScale::parse("-1"), None);
        assert_eq!(IdeScale::parse("a"), None);
    }
}
