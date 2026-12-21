// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/util/ui/StatusText.java
// - platform/platform-api/src/com/intellij/ui/SimpleColoredComponent.java (the fragment's size)

//! The text an empty component shows over itself (`StatusText`, a tree's or list's empty text):
//! a `SimpleColoredComponent` in the grayed attributes, centered horizontally and a third of the
//! way down (`showAboveCenter`), or halfway down; with a secondary line below it, such as a link.

use std::rc::Rc;

use gpui::{AnyElement, App, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Size, Styled, Window, div, prelude::*, px};

use crate::colored_text::{IPAD_LEFT, TEXT_BORDER};
use crate::current_theme::window as window_theme;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `SimpleColoredComponent`'s `ipad` (1, 2) and its empty 1 pixel border on every side.
const IPAD_Y: i32 = 1;
const BORDER: i32 = TEXT_BORDER as i32;

/// Where the text component goes in its owner of `owner` size (`getTextComponentBound`): its
/// origin and size, in whole pixels.
pub fn bounds(owner: Size<f32>, text_width: f32, font_height: i32, above_center: bool) -> (i32, i32, i32, i32) {
    let width = (IPAD_LEFT as i32 * 2 + BORDER * 2) + text_width.ceil() as i32;
    let height = IPAD_Y * 2 + BORDER * 2 + font_height;
    let x = (owner.width as i32 - width) / 2;
    let y = (owner.height as i32 - height) / if above_center { 3 } else { 2 };
    (x, y, width, height)
}

/// The gap below each line but the last (`DEFAULT_Y_GAP`).
const Y_GAP: i32 = 2;

/// What a line does when clicked (`appendSecondaryText`'s listener).
pub type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A line of the status text: its text, its color (the grayed `DEFAULT_ATTRIBUTES`, or
/// `LINK_PLAIN_ATTRIBUTES`' link color), and what a click does.
pub struct StatusLine {
    pub text: SharedString,
    pub color: Hsla,
    pub on_click: Option<ClickHandler>,
}

impl StatusLine {
    /// A line in the grayed attributes (`StatusText.DEFAULT_ATTRIBUTES`).
    pub fn text(text: impl Into<SharedString>, cx: &App) -> Self {
        Self { text: text.into(), color: window_theme::info_foreground(cx.theme()), on_click: None }
    }

    /// A link line (`SimpleTextAttributes.LINK_PLAIN_ATTRIBUTES`, `JBUI.CurrentTheme.Link`).
    pub fn link(text: impl Into<SharedString>, on_click: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> Self {
        let color = cx.theme().color_or("Link.activeForeground", 0x548AF7);
        Self { text: text.into(), color, on_click: Some(Rc::new(on_click)) }
    }
}

/// The status text in an owner of `owner` size, as an absolutely placed element.
pub fn status_text(text: SharedString, owner: Size<f32>, above_center: bool, window: &Window, cx: &App) -> AnyElement {
    status_lines(vec![StatusLine::text(text, cx)], owner, above_center, window, cx)
}

/// The status text's lines in an owner of `owner` size, one below the other `Y_GAP` apart and each
/// centered in the column (`updateBounds` with `myCenterAlignText`), the column placed as
/// [`bounds`] places it.
pub fn status_lines(lines: Vec<StatusLine>, owner: Size<f32>, above_center: bool, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let widths: Vec<f32> = lines.iter().map(|line| f32::from(java_string_width(&line.text, &font, theme.ui_font_size, window))).collect();
    // Each line's `SimpleColoredComponent` size, then the column's.
    let line_width = |text_width: f32| (IPAD_LEFT as i32 * 2 + BORDER * 2) + text_width.ceil() as i32;
    let line_height = IPAD_Y * 2 + BORDER * 2 + metrics.height;
    let column_width = widths.iter().map(|&width| line_width(width)).max().unwrap_or(0);
    let column_height = line_height * lines.len() as i32 + Y_GAP * lines.len().saturating_sub(1) as i32;
    let x = (owner.width as i32 - column_width) / 2;
    let y = (owner.height as i32 - column_height) / if above_center { 3 } else { 2 };
    let baseline = metrics.colored_component_baseline(line_height);
    div()
        .absolute()
        .left(px(x as f32))
        .top(px(y as f32))
        .children(lines.into_iter().zip(widths).enumerate().map(|(index, (line, width))| {
            let own = line_width(width);
            let top = (line_height + Y_GAP) * index as i32;
            div()
                .id(("status-line", index))
                .absolute()
                .left(px(((column_width - own) / 2) as f32))
                .top(px(top as f32))
                .w(px(own as f32))
                .h(px(line_height as f32))
                .when_some(line.on_click, |d, on_click| {
                    // `StatusText`'s mouse listener: a link under the pointer shows the hand and
                    // runs on a click.
                    d.cursor_pointer().on_click(move |_, window, cx| on_click(window, cx))
                })
                .child(
                    div()
                        .absolute()
                        .left(px(IPAD_LEFT + TEXT_BORDER))
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(line.color)
                        .child(line.text),
                )
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sits_a_third_of_the_way_down() {
        // A 268 by 155 tree with a 190 pixel text and a 17 pixel font: 196 by 21 at (36, 44).
        assert_eq!(bounds(gpui::size(268., 155.), 190., 17, true), (36, 44, 196, 21));
        assert_eq!(bounds(gpui::size(268., 155.), 190., 17, false).1, 67);
    }
}
