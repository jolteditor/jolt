// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/util/ui/StatusText.java
// - platform/platform-api/src/com/intellij/ui/SimpleColoredComponent.java (the fragment's size)

//! The text an empty component shows over itself (`StatusText`, a tree's or list's empty text):
//! a `SimpleColoredComponent` in the grayed attributes, centered horizontally and a third of the
//! way down (`showAboveCenter`), or halfway down; with a secondary line below it, such as a link.

use std::rc::Rc;

use gpui::{AnyElement, App, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Size, Styled, Window, div, prelude::*, px};

use crate::colored_text::{ICON_SIZE, ICON_TEXT_GAP, IPAD_LEFT, TEXT_BORDER};
use crate::current_theme::window as window_theme;
use crate::text_metrics::java_text_width;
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

/// `StatusText.getPreferredSize` for one line of `text`: its `SimpleColoredComponent` (the text,
/// the ipad and the border).
pub fn preferred_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let width = java_text_width(text, &font, theme.ui_font_size, window);
    (IPAD_LEFT as i32 * 2 + BORDER * 2) as f32 + width.ceil()
}

/// UIBundle `message.nothingToShow`: `StatusText`'s default text.
pub const NOTHING_TO_SHOW: &str = "Nothing to show";

/// The gap below each line but the last (`DEFAULT_Y_GAP`).
const Y_GAP: i32 = 2;

/// What a line does when clicked (`appendSecondaryText`'s listener).
pub type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A piece of a line of the status text: its text, its color (the grayed `DEFAULT_ATTRIBUTES`, or
/// `LINK_PLAIN_ATTRIBUTES`' link color), and what a click on it does.
pub struct StatusFragment {
    pub text: SharedString,
    pub color: Hsla,
    pub on_click: Option<ClickHandler>,
}

/// Makes the lines of the status text anew for every frame.
pub type StatusLines = Rc<dyn Fn(&App) -> Vec<StatusLine>>;

/// A line of the status text, a `SimpleColoredComponent` of an icon, if any, and fragments one after the other.
pub struct StatusLine {
    pub icon: Option<SharedString>,
    pub fragments: Vec<StatusFragment>,
}

impl StatusLine {
    /// A line in the grayed attributes (`StatusText.DEFAULT_ATTRIBUTES`).
    pub fn text(text: impl Into<SharedString>, cx: &App) -> Self {
        Self { icon: None, fragments: Vec::new() }.append_text(text, cx)
    }

    /// The line with an icon before its text.
    pub fn with_icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    /// A link line (`SimpleTextAttributes.LINK_PLAIN_ATTRIBUTES`, `JBUI.CurrentTheme.Link`).
    pub fn link(text: impl Into<SharedString>, on_click: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> Self {
        let color = cx.theme().color_or("Link.activeForeground", 0x548AF7);
        Self { icon: None, fragments: vec![StatusFragment { text: text.into(), color, on_click: Some(Rc::new(on_click)) }] }
    }

    /// The line with grayed text after it (`appendSecondaryText` with `DEFAULT_ATTRIBUTES`).
    pub fn append_text(mut self, text: impl Into<SharedString>, cx: &App) -> Self {
        self.fragments.push(StatusFragment { text: text.into(), color: window_theme::info_foreground(cx.theme()), on_click: None });
        self
    }
}

/// The status text in an owner of `owner` size, as an absolutely placed element.
pub fn status_text(text: SharedString, owner: Size<f32>, above_center: bool, window: &Window, cx: &App) -> AnyElement {
    status_lines(text.lines().map(|line| StatusLine::text(line.to_owned(), cx)).collect(), owner, above_center, window, cx)
}

/// The status text's lines in an owner of `owner` size, one below the other `Y_GAP` apart and each
/// centered in the column (`updateBounds` with `myCenterAlignText`), the column placed as
/// [`bounds`] places it.
pub fn status_lines(lines: Vec<StatusLine>, owner: Size<f32>, above_center: bool, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    // Each fragment's width, and the line's (`SimpleColoredComponent.computeTextWidth`).
    let widths: Vec<Vec<f32>> = lines
        .iter()
        .map(|line| line.fragments.iter().map(|fragment| java_text_width(&fragment.text, &font, theme.ui_font_size, window)).collect())
        .collect();
    // Each line's `SimpleColoredComponent` size, then the column's.
    let icon_width = |line: &StatusLine| if line.icon.is_some() { ICON_SIZE + ICON_TEXT_GAP } else { 0. };
    let line_width = |line: &StatusLine, widths: &[f32]| {
        (IPAD_LEFT as i32 * 2 + BORDER * 2) + icon_width(line) as i32 + widths.iter().sum::<f32>().ceil() as i32
    };
    let line_height = |line: &StatusLine| {
        IPAD_Y * 2 + BORDER * 2 + if line.icon.is_some() { metrics.height.max(ICON_SIZE as i32) } else { metrics.height }
    };
    let column_width = lines.iter().zip(&widths).map(|(line, widths)| line_width(line, widths)).max().unwrap_or(0);
    let column_height = lines.iter().map(line_height).sum::<i32>() + Y_GAP * lines.len().saturating_sub(1) as i32;
    let x = (owner.width as i32 - column_width) / 2;
    let y = (owner.height as i32 - column_height) / if above_center { 3 } else { 2 };
    let mut next_top = 0;
    div()
        .absolute()
        .left(px(x as f32))
        .top(px(y as f32))
        .children(lines.into_iter().zip(widths).enumerate().map(|(index, (line, widths))| {
            let (own, height) = (line_width(&line, &widths), line_height(&line));
            let top = next_top;
            next_top += height + Y_GAP;
            let baseline = metrics.colored_component_baseline(height);
            let icon_left = IPAD_LEFT + TEXT_BORDER;
            let mut x = icon_left + icon_width(&line);
            div()
                .absolute()
                .left(px(((column_width - own) / 2) as f32))
                .top(px(top as f32))
                .w(px(own as f32))
                .h(px(height as f32))
                .children(line.icon.map(|path| {
                    let top = (height - ICON_SIZE as i32) / 2;
                    div().absolute().left(px(icon_left)).top(px(top as f32)).size(px(ICON_SIZE)).child(crate::icon(path))
                }))
                .children(line.fragments.into_iter().zip(widths).enumerate().map(|(fragment_index, (fragment, width))| {
                    let left = x;
                    x += width;
                    div()
                        .id(("status-fragment", index * 64 + fragment_index))
                        .absolute()
                        .left(px(left))
                        .top(metrics.top_for_baseline(baseline))
                        .w(px(width))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(fragment.color)
                        .when_some(fragment.on_click, |d, on_click| {
                            // `StatusText`'s mouse listener: a link under the pointer
                            // (`findFragmentAt`) shows the hand and runs on a click.
                            d.cursor_pointer().on_click(move |_, window, cx| on_click(window, cx))
                        })
                        .child(fragment.text)
                }))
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
