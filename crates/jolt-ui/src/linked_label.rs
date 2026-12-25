// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBLabel.java (setCopyable, setIconWithAlignment)
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanelUi.java (createWarningHtmlText)

//! A label with an icon at its top and lines of text with links in them (a `JBLabel` with HTML).

use gpui::{App, ClickEvent, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::link_label::LinkLabel;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics, icon};

/// The icon's size, and `JLabel.getIconTextGap`.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 4.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A part of a line.
pub enum LabelPart {
    Text(SharedString),
    Link(SharedString, ClickHandler),
}

#[derive(IntoElement)]
pub struct LinkedLabel {
    id: SharedString,
    icon: SharedString,
    lines: Vec<Vec<LabelPart>>,
}

impl LinkedLabel {
    pub fn new(id: impl Into<SharedString>, icon: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon: icon.into(), lines: Vec::new() }
    }

    pub fn line(mut self, parts: Vec<LabelPart>) -> Self {
        self.lines.push(parts);
        self
    }

    /// The width it needs to show its lines whole.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = |part: &LabelPart| f32::from(java_string_width(part.text(), &font, theme.ui_font_size, window));
        ICON_SIZE + ICON_GAP + self.lines.iter().map(|parts| parts.iter().map(width).sum()).fold(0., f32::max)
    }
}

impl LabelPart {
    fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Link(text, _) => text,
        }
    }

    pub fn link(text: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self::Link(text.into(), Box::new(on_click))
    }

    /// A message (`IdeBundle.message`) with its `{0}`, `{1}`… replaced by parts.
    pub fn message(text: &str, mut arguments: Vec<Vec<LabelPart>>) -> Vec<LabelPart> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some((index, after)) = rest[start + 1..].split_once('}') else { break };
            let Some(argument) = index.parse::<usize>().ok().and_then(|index| arguments.get_mut(index)) else { break };
            if start > 0 {
                parts.push(Self::Text(rest[..start].to_owned().into()));
            }
            parts.append(argument);
            rest = after;
        }
        if !rest.is_empty() {
            parts.push(Self::Text(rest.to_owned().into()));
        }
        parts
    }
}

impl RenderOnce for LinkedLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let height = metrics.height as f32;
        let mut links = 0;
        let lines: Vec<_> = self
            .lines
            .into_iter()
            .map(|parts| {
                let parts = parts.into_iter().map(|part| match part {
                    LabelPart::Text(text) => div()
                        .flex_none()
                        .relative()
                        .w(java_string_width(&text, &font, size, window))
                        .h(px(height))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                                .line_height(metrics.line_height())
                                .whitespace_nowrap()
                                .font(font.clone())
                                .text_size(size)
                                .text_color(foreground)
                                .child(text),
                        )
                        .into_any_element(),
                    LabelPart::Link(text, on_click) => {
                        links += 1;
                        LinkLabel::new(SharedString::from(format!("{}-{links}", self.id)), text)
                            .font_size(size)
                            .html()
                            .on_click(on_click)
                            .into_any_element()
                    }
                });
                div().flex_none().flex().h(px(height)).children(parts)
            })
            .collect();
        div()
            .flex_none()
            .flex()
            .gap(px(ICON_GAP))
            .child(div().flex_none().size(px(ICON_SIZE)).child(icon(self.icon)))
            // The text's view clips what a line drawn at its left edge covers outside it.
            .child(div().flex_none().overflow_hidden().flex().flex_col().children(lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_links_into_a_message() {
        let link = |text: &'static str| LabelPart::link(text, |_, _, _| {});
        let text = |parts: Vec<LabelPart>| -> Vec<String> {
            let text = |part| match part {
                LabelPart::Text(text) => text.to_string(),
                LabelPart::Link(text, _) => format!("<{text}>"),
            };
            parts.into_iter().map(text).collect()
        };
        let parts =
            LabelPart::message("{0} and {1} clash.", vec![vec![link("A"), LabelPart::Text(", ".into()), link("B")], vec![link("2 more")]]);
        assert_eq!(text(parts), ["<A>", ", ", "<B>", " and ", "<2 more>", " clash."]);
        assert_eq!(text(LabelPart::message("None {x}", Vec::new())), ["None {x}"]);
    }
}
