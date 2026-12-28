// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/CompressibleTabsRow.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt (IslandsTabPainterAdapter)

//! Where the parts of a tab's label go: its icon, its text and the buttons beside them, and what gives way when it is cut off.

use gpui::{Edges, Hsla, Pixels, Styled as _, div, px};

use super::rows::TabInsets;
use crate::FontMetrics;
use crate::current_theme::editor_tabs;

/// `TabLabel.ActionsPosition`: where the buttons are beside the content, if there is room for any.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ActionsPosition {
    Left,
    Right,
    None,
}

/// `TabLayout.getMaxPinnedTabWidth`: how long a pinned tab's label gets (the registry key `ide.editor.max.pinned.tab.width`).
pub const MAX_PINNED_WIDTH: Pixels = px(2000.);

/// What a label is laid out from.
pub struct LabelParts {
    pub height: Pixels,
    pub insets: Edges<Pixels>,
    /// `UiDecoration`: what is free before and after the content, and between its icon and the text.
    pub content: (Pixels, Pixels),
    pub icon_gap: Pixels,
    pub actions: ActionsPosition,
    /// How wide what follows the content is: its buttons, or just the dot of a changed file.
    pub trailing: Pixels,
    pub text_width: Pixels,
    /// None for a label without an icon.
    pub icon: Option<gpui::Size<Pixels>>,
    /// `SimpleColoredComponent.setIconOnTheRight`.
    pub icon_at_end: bool,
}

/// Where the parts of a tab label go, from its top-left corner.
#[derive(Clone, Debug)]
pub struct LabelGeometry {
    pub insets: Edges<Pixels>,
    pub content: (Pixels, Pixels),
    pub icon_gap: Pixels,
    pub actions: ActionsPosition,
    pub trailing: Pixels,
    pub text_width: Pixels,
    pub icon_width: Pixels,
    /// How far the text before the icon goes (`doPaintText`), for an icon at the end: whole pixels of its border and its own width. What
    /// the component is wider by stays free after the icon.
    pub icon_at_end: Option<Pixels>,
    /// `TabLabel.isCompressionEnabled`.
    pub is_squeezed: bool,
    /// The text's component (`SimpleColoredComponent`).
    pub component_y: Pixels,
    pub component_height: Pixels,
    pub height: Pixels,
    pub width: Pixels,
    pub icon_x: Pixels,
    pub icon_y: Pixels,
    pub text_x: Pixels,
    pub text_top: Pixels,
    pub text_line_height: Pixels,
    pub close_x: Pixels,
}

/// What the places of a label's parts depend on.
#[derive(Clone, Copy, Debug, Default)]
pub struct LabelState {
    pub pinned: bool,
    pub hovered: bool,
    pub selected: bool,
}

/// How the tabs lay out a label that they cut off.
#[derive(Clone, Copy, Debug, Default)]
pub struct LabelRules {
    /// `JBTabsImpl.isSingleRow`: what is cut off fades out.
    pub single_row: bool,
    /// `TabLabelLayout.layoutScrollable`: the parts stay where they go with enough room.
    pub keeps_places: bool,
    /// How wide the buttons are.
    pub button: Pixels,
}

/// Where a label puts its parts in the width it is given (`TabLabel.TabLabelLayout`).
#[derive(Clone, Copy, Debug)]
pub struct LabelLayout {
    pub width: Pixels,
    pub pill_width: Pixels,
    /// Where the room for the text ends.
    pub text_end: Pixels,
    /// None if there is no room for the buttons.
    pub close_x: Option<Pixels>,
    pub is_cut: bool,
    /// How far the content goes to the left into the buttons' room.
    pub shift: Pixels,
    /// How much of the icon is cut off.
    pub icon_cut: Pixels,
    pub fade: Option<LabelFade>,
}

/// What fades out at the end of a cut off label.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LabelFade {
    Text,
    Label,
}

impl LabelGeometry {
    /// A file's icon and a tab's button.
    pub const ICON_SIZE: Pixels = px(16.);

    /// The label's content (`SimpleColoredComponent`, no ipad) is as tall as the text or the icon, centered in the label less its
    /// insets (`Centerizer`); the icon is centered in it too.
    pub fn new(parts: LabelParts, metrics: &FontMetrics) -> Self {
        let icon = parts.icon.unwrap_or(gpui::size(px(0.), Self::ICON_SIZE));
        let icon_height = f32::from(icon.height) as i32;
        let content_height = f32::from(parts.height - parts.insets.top - parts.insets.bottom) as i32;
        let component_height = metrics.height.max(icon_height);
        let component_y = f32::from(parts.insets.top) as i32 + (content_height / 2 - component_height / 2);
        let icon_y = component_y + (component_height - icon_height) / 2;
        let baseline = component_y + metrics.colored_component_baseline(component_height);
        let mut geometry = Self {
            insets: parts.insets,
            content: parts.content,
            icon_gap: parts.icon_gap,
            actions: parts.actions,
            trailing: parts.trailing,
            text_width: parts.text_width.ceil(),
            icon_width: icon.width,
            icon_at_end: parts.icon_at_end.then(|| (px(1.) + parts.text_width).floor()),
            is_squeezed: false,
            component_y: px(component_y as f32),
            component_height: px(component_height as f32),
            height: parts.height,
            icon_y: px(icon_y as f32),
            text_top: metrics.top_for_baseline(baseline),
            text_line_height: metrics.line_height(),
            // `arrange` puts them in their places.
            width: px(0.),
            icon_x: px(0.),
            text_x: px(0.),
            close_x: px(0.),
        };
        geometry.arrange();
        geometry
    }

    /// The parts beside each other.
    fn arrange(&mut self) {
        // The button is outside of the content's insets.
        let at_left = self.actions == ActionsPosition::Left;
        let start = self.insets.left + if at_left { self.button_before() } else { px(0.) } + self.content.0;
        let icon = if self.icon_width > px(0.) { self.icon_width + self.icon_gap } else { px(0.) };
        // The component's own text border (`SimpleColoredComponent.border`, `JBUI.Borders.empty(1)`, which `label.border = null` leaves
        // alone) adds a pixel on each side of the text.
        self.text_x = start + if self.icon_at_end.is_some() { px(0.) } else { icon } + px(1.);
        let text_end = self.text_x + self.text_width + px(1.);
        self.icon_x = start + self.icon_at_end.map_or(px(0.), |text| text + self.icon_gap);
        let end = text_end + if self.icon_at_end.is_some() { icon } else { px(0.) } + self.content.1;
        self.close_x = if at_left { self.insets.left } else { end };
        self.width = end + self.trailing + self.insets.right;
    }

    /// How wide the buttons before the content are.
    fn button_before(&self) -> Pixels {
        Self::ICON_SIZE
    }

    pub fn layout(&self, given: Option<Pixels>, rules: LabelRules, state: LabelState) -> LabelLayout {
        /// `TabLabel.MIN_WIDTH_TO_CROP_ICON`.
        const MIN_WIDTH_TO_CROP_ICON: Pixels = px(39.);
        let LabelState { pinned, hovered, selected } = state;
        let width = given.unwrap_or(self.width);
        // `TabLabel.createLayeredIcon`.
        let icon_cut = if self.is_squeezed && self.icon_width > px(0.) {
            (MIN_WIDTH_TO_CROP_ICON - width).clamp(px(0.), Self::ICON_SIZE / 2.)
        } else {
            px(0.)
        };
        let preferred = self.width - icon_cut;
        let is_cut = width < preferred;
        let is_faded = rules.single_row && width < preferred - editor_tabs::TOP_BORDER;
        let shift = px(0.);
        let at_left = self.actions == ActionsPosition::Left;
        if given.is_none() || is_cut && rules.keeps_places {
            let fade = is_faded.then_some(LabelFade::Label);
            let (text_end, close_x) = (self.width, Some(self.close_x));
            return LabelLayout { width, pill_width: self.width, text_end, close_x, is_cut, shift, icon_cut, fade };
        }
        // `layoutCompressible`: the content takes the button's room.
        if is_cut && self.is_squeezed && !pinned && !hovered && !selected {
            let before = if at_left { self.button_before() } else { px(0.) };
            let shift = before.min(preferred - width);
            let start = self.insets.left + before - shift;
            let content = preferred - self.insets.left - before - self.trailing - self.insets.right;
            let shown = content.min(width - self.insets.right - start);
            let fade = (rules.single_row && shown < content - editor_tabs::TOP_BORDER).then_some(LabelFade::Text);
            // `IslandsTabPainterAdapter.calcTabLabelWidth`: up to the end of the content, which may not need all of the width.
            let (text_end, pill_width) = (start + shown, start + shown + self.insets.right);
            return LabelLayout { width, pill_width, text_end, close_x: None, is_cut, shift, icon_cut, fade };
        }
        // Else the button stays inside, and the text gives way (`BorderLayout`).
        let text_end = width - self.insets.right - if at_left { px(0.) } else { rules.button };
        let close_x = Some(if at_left { self.close_x } else { text_end });
        let fade = is_faded.then_some(LabelFade::Text);
        LabelLayout { width, pill_width: width, text_end, close_x, is_cut, shift, icon_cut, fade }
    }

    /// With the content where a layout puts it.
    pub fn fitted(mut self, layout: &LabelLayout) -> Self {
        self.icon_x -= layout.shift;
        self.text_x -= layout.shift + layout.icon_cut;
        self.icon_width -= layout.icon_cut;
        self
    }

    /// `CompressibleTabsRow.createTabInsets`.
    pub fn tab_insets(&self) -> TabInsets {
        let (left, right) = (self.insets.left, self.insets.right);
        let (before, after) = self.content;
        let (corner_to_text, corner_to_actions, actions) = match self.actions {
            ActionsPosition::Right => (left + before, right, after),
            ActionsPosition::Left => (right + after, left, before),
            ActionsPosition::None => (right + after, left + before, px(0.)),
        };
        TabInsets {
            corner_to_text: corner_to_text.into(),
            icon: self.icon_gap.into(),
            actions: actions.into(),
            corner_to_actions: corner_to_actions.into(),
        }
    }

    /// `CompressibleTabsRow.createUiDecoration`: with less around the parts.
    pub fn squeezed(mut self, insets: TabInsets) -> Self {
        let (text, actions, corner) = (px(insets.corner_to_text), px(insets.actions), px(insets.corner_to_actions));
        (self.insets.left, self.insets.right, self.content) = match self.actions {
            ActionsPosition::Right => (text, corner, (px(0.), actions)),
            ActionsPosition::Left => (corner, text, (actions, px(0.))),
            ActionsPosition::None => (corner, text, (px(0.), px(0.))),
        };
        (self.icon_gap, self.is_squeezed) = (px(insets.icon), true);
        self.arrange();
        self
    }
}

/// `TabLabel.paintFadeout`: what fades from `color` over the start of a label, or into it over the end.
pub fn fadeout(left: Pixels, at_start: bool, color: Hsla, top: Pixels, height: Pixels) -> gpui::Div {
    let stops = (gpui::linear_color_stop(color.opacity(0.), 0.), gpui::linear_color_stop(color, 1.));
    let angle = if at_start { 270. } else { 90. };
    let place = div().absolute().left(left).w(editor_tabs::FADEOUT_WIDTH).top(top).h(height);
    place.bg(gpui::linear_gradient(angle, stops.0, stops.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tab 100 wide with its button at 78, or on the left.
    fn tab(close: usize) -> LabelGeometry {
        LabelGeometry {
            insets: Edges { left: px(6.), right: px(6.), ..Default::default() },
            content: (px(4.), px(0.)),
            icon_gap: px(4.),
            actions: if close == 1 { ActionsPosition::Left } else { ActionsPosition::Right },
            trailing: if close == 1 { px(0.) } else { px(16.) },
            text_width: px(46.),
            icon_width: px(16.),
            icon_at_end: None,
            is_squeezed: false,
            component_y: px(0.),
            component_height: px(19.),
            height: px(41.),
            width: px(100.),
            icon_x: px(10.),
            icon_y: px(12.),
            text_x: px(31.),
            text_top: px(12.),
            text_line_height: px(16.),
            close_x: if close == 1 { px(6.) } else { px(78.) },
        }
    }

    /// Those of editor tabs in a row that scrolls, with the button placed as in their settings.
    fn rules(close: usize, state: LabelState, scrolls: bool) -> LabelRules {
        let button = if state.pinned || close != 2 { px(16.) } else { px(0.) };
        LabelRules { single_row: true, keeps_places: scrolls && !state.pinned && close == 0, button }
    }

    fn cut(close: usize, pinned: bool, keeps_places: bool) -> (f32, f32, Option<LabelFade>) {
        let state = LabelState { pinned, hovered: !keeps_places, selected: false };
        let layout = tab(close).layout(Some(px(80.)), rules(close, state, keeps_places), state);
        (layout.text_end.into(), layout.close_x.map_or(-1., Into::into), layout.fade)
    }

    #[test]
    fn a_cut_off_tab_keeps_its_button_in_view_unless_it_keeps_its_places() {
        let state = LabelState { hovered: true, ..Default::default() };
        assert_eq!(tab(0).layout(None, rules(0, state, true), state).fade, None);
        assert_eq!(cut(0, false, true), (100., 78., Some(LabelFade::Label)));
        assert_eq!(cut(0, false, false), (58., 58., Some(LabelFade::Text)));
        assert_eq!(cut(0, true, true), (58., 58., Some(LabelFade::Text)));
    }

    /// A tab with little around its parts, 87 wide, in `width`: where its icon and text start, where the text ends, its pill's
    /// width, and where its button is.
    fn squeezed(close: usize, width: f32, state: LabelState) -> (f32, f32, f32, f32, Option<f32>) {
        let insets = TabInsets { corner_to_text: 4., icon: 2., actions: 0., corner_to_actions: 1. };
        let geometry = tab(close).squeezed(insets);
        assert_eq!(geometry.width, px(87.));
        let layout = geometry.layout(Some(px(width)), rules(close, state, false), state);
        let geometry = geometry.fitted(&layout);
        let places = [geometry.icon_x, geometry.text_x, layout.text_end, layout.pill_width].map(f32::from);
        (places[0], places[1], places[2], places[3], layout.close_x.map(f32::from))
    }

    #[test]
    fn a_squeezed_tab_gives_the_room_of_its_button_to_the_text() {
        let state = LabelState::default();
        // The text needs no more than there is, so the pill ends before the tab.
        assert_eq!(squeezed(0, 80., state), (4., 23., 70., 71., None));
        assert_eq!(squeezed(0, 60., state), (4., 23., 59., 60., None));
        // The icon is cut off in the end.
        assert_eq!(squeezed(0, 35., state), (4., 19., 34., 35., None));
        assert_eq!(squeezed(0, 20., state), (4., 15., 19., 20., None));
        let hovered = LabelState { hovered: true, ..Default::default() };
        assert_eq!(squeezed(0, 60., hovered), (4., 23., 43., 60., Some(43.)));
        // A button before the content goes little by little.
        assert_eq!(squeezed(1, 80., state), (10., 29., 76., 80., None));
        assert_eq!(squeezed(1, 60., state), (1., 20., 56., 60., None));
    }

    #[test]
    fn a_text_has_the_room_of_a_button_on_the_other_side_or_of_none() {
        assert_eq!(cut(1, false, false), (74., 6., Some(LabelFade::Text)));
        assert_eq!(cut(2, false, false).0, 74.);
        // A pin shows without close buttons too.
        assert_eq!(cut(2, true, false).0, 58.);
    }
}
