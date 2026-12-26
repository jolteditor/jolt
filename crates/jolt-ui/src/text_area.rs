// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt.

//! A text area of several lines in its scroll pane, with the border that such a pane has (`JBTextArea` in a `JBScrollPane`).
//! Long lines aren't wrapped.

use gpui::prelude::FluentBuilder as _;
use gpui::{App, Entity, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, canvas, div, px};

use crate::text_field::{PlaceholderShows, TextField, TextFieldStyle};
use crate::{ActiveTheme as _, darcula, java2d, scrollbar};

/// `DarculaScrollPaneBorder.getVisualPadding`, around the line, where the focus ring goes.
const VISUAL_PADDING: f32 = 2.;
/// `getBorderInsets`.
const BORDER: f32 = VISUAL_PADDING + darcula::LW;

/// Fills the room it has.
#[derive(IntoElement)]
pub struct TextArea {
    field: Entity<TextField>,
    /// `JTextArea.setMargin`.
    margin: f32,
}

impl TextArea {
    /// Shows `field`, which is of several lines ([`Self::field`]).
    pub fn new(field: Entity<TextField>) -> Self {
        Self { field, margin: 0. }
    }

    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin;
        self
    }

    /// A field of several lines in the editor's font (`EditorUtil.getEditorFont`).
    pub fn field(cx: &mut App) -> Entity<TextField> {
        let theme = cx.theme();
        let style = TextFieldStyle {
            font: theme.editor_font(),
            font_size: theme.editor_font_size,
            color: theme.color_or("TextArea.foreground", 0xDFE1E5),
            placeholder_color: theme.color_or("Component.infoForeground", 0x73767C),
            selection: theme.color_or("TextArea.selectionBackground", 0x2E436E),
            caret: theme.color_or("TextArea.caretForeground", 0xCED0D6),
            top_aligned: true,
            placeholder: PlaceholderShows::Always,
        };
        gpui::AppContext::new(cx, |cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            field.set_style(style);
            field
        })
    }

    /// The height that shows `rows` lines (`JTextArea.getPreferredSize`), with the scroll pane's border.
    pub fn height(rows: usize, margin: f32, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::text_metrics::FontMetrics::new(&theme.editor_font_family, theme.editor_font_size, theme.editor_weight, cx);
        rows as f32 * font.height as f32 + 2. * (margin + BORDER)
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.field.read(cx).has_focus(window);
        let theme = cx.theme();
        // `DarculaUIUtil.COMPONENT_ARC`.
        let arc = theme.int("Component.arc", 8) as f32;
        let background = theme.color_or("TextArea.background", 0x191A1C);
        let color =
            if focused { theme.color_or("Component.focusColor", 0x3871E1) } else { theme.color_or("Component.borderColor", 0x40434A) };
        let border = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let [x, y] = [bounds.origin.x, bounds.origin.y].map(|at| f32::from(at) + VISUAL_PADDING);
                let [w, h] = [bounds.size.width, bounds.size.height].map(|side| f32::from(side) - 2. * VISUAL_PADDING);
                java2d::fill_even_odd(&darcula::inside_component_border(x, y, w, h, arc), background, bounds, window, cx);
                java2d::fill_even_odd(&darcula::component_border(x, y, w, h, focused, darcula::BW, arc), color, bounds, window, cx);
            },
        );
        self.field.update(cx, |field, _| field.set_insets((px(self.margin), px(self.margin))));
        // An opaque bar takes its room from the text, an overlay one lies over it (`JBScrollPane.Layout`).
        let opaque = scrollbar::style(cx) == scrollbar::Style::Legacy;
        let bars = self.field.read(cx).bars();
        let text = div().absolute().inset_0().px(px(self.margin)).when(opaque, |text| text.right(scrollbar::THICKNESS));
        let pane = div().absolute().inset(px(BORDER)).overflow_hidden().child(text.child(self.field)).when_some(
            bars,
            |pane, [vertical, horizontal]| {
                pane.child(scrollbar::overlay(&vertical, scrollbar::Axis::Vertical, false)).child(scrollbar::overlay(
                    &horizontal,
                    scrollbar::Axis::Horizontal,
                    true,
                ))
            },
        );
        div().relative().size_full().child(border.absolute().size_full()).child(pane)
    }
}
