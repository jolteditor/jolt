// Copyright 2000-2022 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/SegmentedButtonComponent.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/SegmentedButtonToolbar.kt

//! A segmented button (`SegmentedButtonComponent`) of icon segments, as the diff viewer's tool
//! chooser shows: a rounded outline, the segments in a row inside it (`ActionButtonWithText`s
//! with `SegmentedButtonLook`), and a frame around the selected one painted over them.

use std::rc::Rc;

use crate::darcula::{BW, LW};
use crate::help_tooltip::HelpTooltip;
use crate::java2d::{fill_even_odd, fill_even_odd_gradient, round_rectangle};
use crate::{ActiveTheme, icon};
use gpui::{
    App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    px,
};

/// `IntelliJSpacingConfiguration`'s gaps around a segment's content (`DiffToolChooser` sets it).
const HORIZONTAL_GAP: f32 = 12.;
const VERTICAL_GAP: f32 = 3.;
/// `ActionButtonWithText.getMargins`: `JBUI.insets(0, BUTTONS_GAP)`.
const BUTTONS_GAP: f32 = 4.;
const ICON_SIZE: f32 = 16.;
/// `SegmentedButtonBorder.getBorderInsets`: `BW + LW`.
const INSETS: f32 = BW + LW;

pub type OnSelect = Rc<dyn Fn(&mut Window, &mut App)>;

/// A segment: its icon, its tooltip (`SegmentedButton.createPresentation(icon, toolTipText)`) and
/// what choosing it does.
pub struct Segment {
    pub icon: SharedString,
    pub help: Option<HelpTooltip>,
    pub on_select: Option<OnSelect>,
    /// Shows but does nothing yet (the unported mark).
    pub unported: bool,
}

#[derive(IntoElement)]
pub struct SegmentedButton {
    id: SharedString,
    segments: Vec<Segment>,
    selected: Option<usize>,
}

impl SegmentedButton {
    pub fn new(id: impl Into<SharedString>, segments: Vec<Segment>, selected: Option<usize>) -> Self {
        Self { id: id.into(), segments, selected }
    }

    /// A segment's size (`SegmentedButton.getPreferredSize`): the icon in its margins with the
    /// spacing's gaps either side, at least the button's minimum height less 2.
    pub fn segment_size(cx: &App) -> (f32, f32) {
        let minimum = f32::from(cx.theme().size("Button.minimumSize", jolt_theme::Size { width: 72, height: 24 }).height);
        (ICON_SIZE + 2. * BUTTONS_GAP + 2. * HORIZONTAL_GAP, (ICON_SIZE + 2. * VERTICAL_GAP).max(minimum - 2.))
    }

    /// The component's size: its segments in a row in the border's insets.
    pub fn size(segments: usize, cx: &App) -> (f32, f32) {
        let (width, height) = Self::segment_size(cx);
        (segments as f32 * width + 2. * INSETS, height + 2. * INSETS)
    }

    /// `DslComponentProperty.VISUAL_PADDINGS`: `BW` all round.
    pub const VISUAL_PADDING: f32 = BW;
}

impl RenderOnce for SegmentedButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        // `DarculaUIUtil.BUTTON_ARC`.
        let arc = theme.int("Button.arc", 6) as f32;
        let (segment_width, segment_height) = Self::segment_size(cx);
        let (width, height) = Self::size(self.segments.len(), cx);
        // `getSegmentedButtonBorderPaint`, not focused (the chooser isn't focusable).
        let outline = (theme.color_or("Button.startBorderColor", 0xBFBFBF), theme.color_or("Button.endBorderColor", 0xB8B8B8));
        let frame = (
            theme.color_or("SegmentedButton.selectedStartBorderColor", 0xBFBFBF),
            theme.color_or("SegmentedButton.selectedEndBorderColor", 0xB8B8B8),
        );
        // `SegmentedButtonLook.getStateBackground`: hovered, or selected (pushed).
        let hover = theme.color_or("ActionButton.hoverBackground", 0x393B40);
        let selected_color = theme.color_or("SegmentedButton.selectedButtonColor", 0x555A5C);
        let hovered = window.use_keyed_state(SharedString::from(format!("{}-hovered", self.id)), cx, |_, _| None::<usize>);
        let hovered_index = *hovered.read(cx);
        let selected = self.selected;
        let count = self.segments.len();
        let backgrounds: Vec<Option<gpui::Hsla>> = (0..count)
            .map(|i| {
                if selected == Some(i) {
                    Some(selected_color)
                } else if hovered_index == Some(i) {
                    Some(hover)
                } else {
                    None
                }
            })
            .collect();
        let painter = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let gradient = |(start, end): (gpui::Hsla, gpui::Hsla)| ((start, y), (end, y + height));
                // `SegmentedButtonBorder`: the outline `BW` in, `LW` wide (`paintBorder`).
                let ring = |rx: f32, ry: f32, rw: f32, rh: f32| {
                    let mut path = round_rectangle(rx, ry, rw, rh, arc, arc);
                    let inner = (arc - LW).max(0.);
                    path.extend(round_rectangle(rx + LW, ry + LW, rw - 2. * LW, rh - 2. * LW, inner, inner));
                    path
                };
                let (start, end) = gradient(outline);
                fill_even_odd_gradient(&ring(x + BW, y + BW, width - 2. * BW, height - 2. * BW), start, end, bounds, window, cx);
                // The segments' backgrounds (`IdeaActionButtonLook.paintLookBackground`).
                for (i, background) in backgrounds.iter().enumerate() {
                    if let Some(color) = background {
                        let sx = x + INSETS + i as f32 * segment_width;
                        fill_even_odd(
                            &round_rectangle(sx, y + INSETS, segment_width, segment_height, arc, arc),
                            *color,
                            bounds,
                            window,
                            cx,
                        );
                    }
                }
                // The selected segment's frame, painted over the children, a pixel out.
                if let Some(i) = selected {
                    let sx = x + INSETS + i as f32 * segment_width;
                    let (start, end) = gradient(frame);
                    let r = ring(sx - LW, y + INSETS - LW, segment_width + 2. * LW, segment_height + 2. * LW);
                    fill_even_odd_gradient(&r, start, end, bounds, window, cx);
                }
            },
        )
        .absolute()
        .size_full();
        let mut row = div().absolute().left(px(INSETS)).top(px(INSETS)).flex();
        for (i, segment) in self.segments.into_iter().enumerate() {
            let state = hovered.clone();
            // The hover is tracked on an inner element: the tooltip takes the segment's own.
            let inner = div()
                .id(SharedString::from(format!("{}-{i}-hover", self.id)))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(segment.icon).size(px(ICON_SIZE)))
                .on_hover(move |over: &bool, _, cx| {
                    state.update(cx, |hovered, cx| {
                        if *over {
                            *hovered = Some(i);
                        } else if *hovered == Some(i) {
                            *hovered = None;
                        }
                        cx.notify();
                    })
                });
            let mut button =
                div().id(SharedString::from(format!("{}-{i}", self.id))).w(px(segment_width)).h(px(segment_height)).child(inner);
            if let Some(on_select) = segment.on_select {
                button = button.on_click(move |_, window, cx| on_select(window, cx));
            }
            if segment.unported {
                button = crate::unported::Unported::unported(button.relative());
            }
            row = row.child(match segment.help {
                Some(help) => help.install_on(button, SharedString::from(format!("{}-{i}-help", self.id)), window, cx),
                None => button,
            });
        }
        div().id(self.id.clone()).relative().flex_none().w(px(width)).h(px(height)).child(painter).child(row)
    }
}
