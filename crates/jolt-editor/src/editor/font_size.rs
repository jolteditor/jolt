// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (setFontSizeImpl, processMouseWheelEvent)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorColorSchemeDelegate.java (setEditorFontSize)
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ChangeEditorFontSizeAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ResetFontSizeActionBase.java
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (isChangeFontSize)
// - platform/editor-ui-api/src/com/intellij/openapi/editor/colors/EditorFontsConstants.java

//! The font size of one editor, or of all: by actions and with the wheel.

use gpui::{BorrowAppContext as _, ScrollDelta};

use super::*;
use crate::GeneralSettings;

/// `EditorImpl.MIN_FONT_SIZE`.
const SMALLEST: f32 = 4.;
/// The least that the actions go to.
const SMALLEST_BY_ACTION: f32 = 8.;
/// `getMaxEditorFontSize`.
const LARGEST: f32 = 40.;
/// How many pixels of a precise wheel or a trackpad are a turn of a wheel by one, as Java counts them.
const PIXELS_PER_TURN: f32 = 10.;

/// The size that Reset Font Size in All Editors goes back to (`fontSizeToResetEditor`).
#[derive(Clone, Copy)]
pub struct FontSizeToReset(pub f32);

impl gpui::Global for FontSizeToReset {}

/// What changes an editor's font size, by the action's ID.
pub(super) const ACTIONS: &[&str] = &[
    "EditorIncreaseFontSize",
    "EditorDecreaseFontSize",
    "EditorIncreaseFontSizeGlobal",
    "EditorDecreaseFontSizeGlobal",
    "EditorResetFontSize",
    "EditorResetFontSizeGlobal",
];

impl Editor {
    /// The size of the text's font.
    pub fn font_size(&self, cx: &App) -> f32 {
        f32::from(self.font(cx).1)
    }

    pub(super) fn font_size_action(&mut self, id: &str, window: &Window, cx: &mut Context<Self>) {
        let of_all = id.ends_with("Global");
        if id.starts_with("EditorReset") {
            return self.reset_font_size(of_all, window, cx);
        }
        let step = if id.starts_with("EditorIncrease") { 1. } else { -1. };
        let size = self.font_size(cx) + step;
        if (SMALLEST_BY_ACTION..=LARGEST).contains(&size) {
            self.set_font_size(size, None, window, cx);
            if of_all {
                self.set_font_size_of_all(size, cx);
            }
        }
    }

    /// Whether the wheel, and so Reset Font Size, are for all editors (`isWheelFontChangePersistent`).
    pub(super) fn zooms_all(cx: &App) -> bool {
        GeneralSettings::get(cx).wheel_zooms_all
    }

    /// The size that Reset Font Size goes back to, and whether it does so in all editors (`ResetFontSizeActionBase.getStrategy`).
    pub fn font_size_to_reset(of_all: bool, cx: &App) -> (f32, bool) {
        let own = f32::from(cx.theme().editor_font_size);
        let of_all = of_all || Self::zooms_all(cx);
        (if of_all { cx.try_global::<FontSizeToReset>().map_or(own, |size| size.0) } else { own }, of_all)
    }

    pub fn reset_font_size(&mut self, of_all: bool, window: &Window, cx: &mut Context<Self>) {
        let (size, of_all) = Self::font_size_to_reset(of_all, cx);
        if of_all {
            // An editor with a size of its own keeps it, and there is no word of it (`AllEditorsStrategy`).
            self.set_font_size_in_scheme(size, cx);
        } else {
            self.set_font_size(size, None, window, cx);
        }
    }

    /// `adjustGlobalFontSize`.
    fn set_font_size_of_all(&mut self, size: f32, cx: &mut Context<Self>) {
        self.font_size = None;
        self.set_font_size_in_scheme(size, cx);
    }

    fn set_font_size_in_scheme(&mut self, size: f32, cx: &mut Context<Self>) {
        cx.update_global::<Theme, _>(|theme, _| theme.editor_font_size = px(size.clamp(SMALLEST, LARGEST)));
        cx.emit(EditorEvent::FontSizeOfAllChanged);
        cx.refresh_windows();
    }

    /// `setFontSizeImpl`: keeps what is at `center`, a point in the window, where it is; without one, the text's top left corner.
    pub(super) fn set_font_size(&mut self, size: f32, center: Option<Point<Pixels>>, window: &Window, cx: &mut Context<Self>) {
        let (bounds, _) = self.painted.get();
        let left = |this: &Self, cx: &App| this.text_left(bounds, &this.gutter(cx), cx);
        let relative = center.map_or(Point::default(), |center| {
            point(f32::from(center.x - left(self, cx)).max(0.).trunc(), f32::from(center.y - bounds.origin.y).trunc())
        });
        let old_height = self.metrics(cx).line_height;
        let at_y = f32::from(self.scroll.y) + relative.y;
        let at_x = f32::from(self.scroll.x) + relative.x;
        let within_line = at_y as i32 % old_height;
        let place = self.position_at(point(left(self, cx) + px(relative.x), bounds.origin.y + px(relative.y)), window, cx);
        let shown = self.projection(cx).map_or(place, |view| view.visual(place));
        // Below the text and right of a line's end, places go on by lines and spaces.
        let lines_below = (at_y as i32 / old_height - shown.line as i32).max(0);
        let text_x = |this: &Self, cx: &App| {
            let shown = this.projection(cx).map_or(place, |view| view.visual(place));
            (shown.line as i32, f32::from(this.x_of(shown, window, cx) - left(this, cx) + this.scroll.x))
        };
        let spaces = ((at_x - text_x(self, cx).1) / self.metrics(cx).space_width).round().max(0.);

        let shown_size = |this: &Self, cx: &App| (this.font_size(cx) + 0.5) as i32;
        let old_size = shown_size(self, cx);
        let own = f32::from(cx.theme().editor_font_size);
        let size = size.clamp(SMALLEST.min(own), LARGEST.max(own));
        self.font_size = (size != own).then_some(px(size));
        self.close_completion(cx);
        self.hint = None;

        let (line, x) = text_x(self, cx);
        let height = self.metrics(cx).line_height;
        let x = (x + spaces * self.metrics(cx).space_width).trunc();
        let y = ((line + lines_below) * height) as f32 - relative.y + ((within_line * height + old_height / 2) / old_height) as f32;
        // The left border stays in view.
        self.scroll.x = if self.scroll.x == px(0.) { px(0.) } else { px((x - relative.x).max(0.)) };
        self.scroll.y = px(y).clamp(px(0.), self.max_scroll_y(cx));
        self.update_stripe_marks(cx);
        if shown_size(self, cx) != old_size {
            cx.emit(EditorEvent::FontSizeChanged);
        }
        cx.notify();
    }

    /// `processMouseWheelEvent`: whether the wheel changes the size.
    pub(super) fn zoom_by_wheel(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let settings = GeneralSettings::get(cx);
        let held = event.modifiers;
        let mac = cfg!(target_os = "macos");
        let zooms = held == gpui::Modifiers { platform: mac, control: !mac, ..Default::default() };
        if !settings.wheel_zooms || !zooms || self.embedded.is_some() || self.one_line || self.excerpt.is_some() {
            self.wheel_turn = 0.;
            return false;
        }
        self.wheel_turn += match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / PIXELS_PER_TURN,
        };
        let turned = self.wheel_turn.trunc();
        self.wheel_turn -= turned;
        let of_all = settings.wheel_zooms_all;
        let size = if of_all { f32::from(cx.theme().editor_font_size) } else { self.font_size(cx) } + turned;
        if turned != 0. && size >= SMALLEST {
            self.set_font_size(size, Some(event.position), window, cx);
            if of_all {
                self.set_font_size_of_all(size, cx);
            }
        }
        true
    }
}
