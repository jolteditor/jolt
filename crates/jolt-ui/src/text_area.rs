// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextAreaUI.java
// - platform/platform-api/src/com/intellij/ui/components/JBTextArea.java
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt

//! A text area of several lines in its scroll pane, with the border that such a pane has (`JBTextArea` in a `JBScrollPane`), or
//! without a pane. Its text is a [`TextField`] of several lines, which wraps long ones if it is told to
//! ([`TextField::set_line_wrap`]).

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, App, Edges, Entity, IntoElement, ParentElement as _, Pixels, RenderOnce, Styled as _, Window, canvas, div, px};

use crate::form::{Outline, outline_ring};
use crate::text_field::{PlaceholderShows, TextField, TextFieldStyle};
use crate::text_metrics::{FontMetrics, java_string_width};
use crate::{ActiveTheme as _, darcula, java2d, scrollbar};

/// `DarculaScrollPaneBorder.getVisualPadding`, around the line, where the focus ring goes.
const VISUAL_PADDING: f32 = 2.;
/// `getBorderInsets`.
pub(crate) const BORDER: f32 = VISUAL_PADDING + darcula::LW;
/// The border that `Row.textArea` gives its area, above and below the text and beside it.
const FORM_INSETS: (f32, f32) = (3., 5.);
/// `COLUMNS_SHORT`: how wide `Row.textArea`'s is, in letters.
pub const COLUMNS_SHORT: usize = 18;

/// Fills the room it has.
#[derive(IntoElement)]
pub struct TextArea {
    field: Entity<TextField>,
    /// `JTextArea.setMargin` or its border, scrolled with the text.
    insets: Edges<Pixels>,
    outline: Option<Outline>,
    pane: bool,
    /// `JScrollPane.setViewportBorder`, which stays in place as the text scrolls.
    viewport_border: Edges<Pixels>,
    /// See [`Self::above_bar`].
    above_bar: Option<(AnyElement, f32, f32)>,
}

impl TextArea {
    /// Shows `field`, which is of several lines ([`Self::field`], [`Self::form_field`]).
    pub fn new(field: Entity<TextField>) -> Self {
        Self { field, insets: Edges::default(), outline: None, pane: true, viewport_border: Edges::default(), above_bar: None }
    }

    /// One in a form (`Row.textArea`).
    pub fn in_form(field: Entity<TextField>) -> Self {
        let (vertical, horizontal) = FORM_INSETS;
        let insets = Edges { top: px(vertical), right: px(horizontal), bottom: px(vertical), left: px(horizontal) };
        Self { insets, ..Self::new(field) }
    }

    pub fn margin(mut self, margin: f32) -> Self {
        self.insets = Edges::all(px(margin));
        self
    }

    /// A validation outline in place of the border (`JComponent.outline`).
    pub fn outline(mut self, outline: Option<Outline>) -> Self {
        self.outline = outline;
        self
    }

    pub fn viewport_border(mut self, border: Edges<Pixels>) -> Self {
        self.viewport_border = border;
        self
    }

    /// A component of that width and height over the vertical scroll bar (`JBScrollBar.LEADING`), which always has its room then.
    pub fn above_bar(mut self, component: impl IntoElement, width: f32, height: f32) -> Self {
        self.above_bar = Some((component.into_any_element(), width, height));
        self
    }

    /// Only the text on its background, without a border or scroll bars.
    pub fn without_pane(mut self) -> Self {
        self.pane = false;
        self
    }

    /// A field of several lines in the editor's font (`EditorUtil.getEditorFont`).
    pub fn field(cx: &mut App) -> Entity<TextField> {
        let theme = cx.theme();
        let (font, size) = (theme.editor_font(), theme.editor_font_size);
        Self::field_in(font, size, PlaceholderShows::Always, cx)
    }

    /// A field of several lines as in a form (`Row.textArea`): in the interface's font, its empty text there until it has the focus
    /// (`TextComponentEmptyText`).
    pub fn form_field(cx: &mut App) -> Entity<TextField> {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        Self::field_in(font, size, PlaceholderShows::Unfocused, cx)
    }

    fn field_in(font: gpui::Font, font_size: Pixels, placeholder: PlaceholderShows, cx: &mut App) -> Entity<TextField> {
        let theme = cx.theme();
        let style = TextFieldStyle {
            font,
            font_size,
            color: theme.color_or("TextArea.foreground", 0xDFE1E5),
            placeholder_color: theme.color_or("Component.infoForeground", 0x73767C),
            selection: theme.color_or("TextArea.selectionBackground", 0x2E436E),
            caret: theme.color_or("TextArea.caretForeground", 0xCED0D6),
            top_aligned: true,
            placeholder,
        };
        let disabled = theme.color_or("TextArea.inactiveForeground", 0x6F737A);
        gpui::AppContext::new(cx, |cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            field.set_takes_tabs(true);
            field.set_takes_breaks(true);
            field.set_style(style);
            field.set_disabled_color(Some(disabled));
            field
        })
    }

    /// The height that shows `rows` lines (`JTextArea.getPreferredSize`), with the scroll pane's border.
    pub fn height(rows: usize, margin: f32, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = FontMetrics::new(&theme.editor_font_family, theme.editor_font_size, theme.editor_weight, cx);
        rows as f32 * font.height as f32 + 2. * (margin + BORDER)
    }

    /// The size of one in a form with that many lines and letters (`JTextArea.getColumnWidth`: as wide as an "m"), with the scroll
    /// pane's border.
    pub fn form_size(rows: usize, columns: usize, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let column: f32 = java_string_width("m", &font, theme.ui_font_size, window).into();
        let row = FontMetrics::new(&font.family, theme.ui_font_size, font.weight, cx).height as f32;
        let (vertical, horizontal) = FORM_INSETS;
        (columns as f32 * column + 2. * (horizontal + BORDER), rows as f32 * row + 2. * (vertical + BORDER))
    }

    /// `DarculaScrollPaneBorder.paintTextAreaBorder` around the background.
    fn frame(&self, focused: bool, enabled: bool, background: gpui::Hsla, cx: &App) -> AnyElement {
        let theme = cx.theme();
        // `DarculaUIUtil.COMPONENT_ARC`.
        let arc = theme.int("Component.arc", 8) as f32;
        // `DarculaNewUIUtil.paintComponentBorder`: a disabled one has neither an outline nor a focus.
        let ring = outline_ring(self.outline, focused, cx).filter(|_| enabled);
        let color = ring.unwrap_or_else(|| match enabled {
            true => theme.color_or("Component.borderColor", 0x40434A),
            false => theme.color_or("Component.disabledBorderColor", 0x393B40),
        });
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let [x, y] = [bounds.origin.x, bounds.origin.y].map(|at| f32::from(at) + VISUAL_PADDING);
                let [w, h] = [bounds.size.width, bounds.size.height].map(|side| f32::from(side) - 2. * VISUAL_PADDING);
                java2d::fill_even_odd(&darcula::inside_component_border(x, y, w, h, arc), background, bounds, window, cx);
                let border = darcula::component_border(x, y, w, h, ring.is_some(), darcula::BW, arc);
                java2d::fill_even_odd(&border, color, bounds, window, cx);
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focused, enabled) = (self.field.read(cx).has_focus(window), self.field.read(cx).is_enabled());
        let background = cx.theme().color_or("TextArea.background", 0x191A1C);
        let insets = self.insets;
        self.field.update(cx, |field, _| field.set_insets(insets));
        if !self.pane {
            return div().size_full().bg(background).child(self.field);
        }
        let frame = self.frame(focused && enabled, enabled, background, cx);
        // An opaque bar takes its room from the text, an overlay one lies over it (`JBScrollPane.Layout`).
        let opaque = scrollbar::style(cx) == scrollbar::Style::Legacy;
        let (bars, [down, across]) = (self.field.read(cx).bars(), self.field.read(cx).scrolls());
        let (above, column, bar_top) = match self.above_bar {
            Some((component, width, height)) => (Some(component), px(width).max(scrollbar::THICKNESS), px(height)),
            None => (None, scrollbar::THICKNESS, px(0.)),
        };
        let border = self.viewport_border;
        let right = if opaque && (down || above.is_some()) { column } else { px(0.) };
        let bottom = if opaque && across { scrollbar::THICKNESS } else { px(0.) };
        let text = div().absolute().overflow_hidden().left(border.left).top(border.top);
        let text = text.right(border.right + right).bottom(border.bottom + bottom);
        let pane = div().absolute().inset(px(BORDER)).overflow_hidden().child(text.child(self.field)).when_some(
            bars,
            |pane, [vertical, horizontal]| {
                let bar = scrollbar::overlay(&vertical, scrollbar::Axis::Vertical, false).top(bar_top).bottom(bottom);
                pane.child(bar).child(scrollbar::overlay(&horizontal, scrollbar::Axis::Horizontal, down))
            },
        );
        let pane = pane.children(above.map(|component| div().absolute().right_0().top_0().w(column).child(component)));
        div().relative().size_full().child(frame).child(pane)
    }
}
