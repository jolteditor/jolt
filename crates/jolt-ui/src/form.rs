// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaNewUIUtil.kt
// - platform/platform-api/src/com/intellij/ui/components/ActionLink.kt (DefaultLinkButtonUI)
// - platform/platform-api/src/com/intellij/ui/dsl/builder/components/DslLabel.kt (comments)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaSpinnerUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java (extensions)

//! The small parts of settings forms: a bordered text field (`DarculaTextFieldUI`), the context
//! help icon, a link (`ActionLink`), a comment (`DslLabel`) and a plain label, each with the size
//! and baseline the Kotlin UI DSL lays them out by.

use gpui::{
    AnyElement, App, Entity, Font, InteractiveElement, IntoElement, ParentElement, PathBuilder, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, point, px,
};

use gpui::prelude::FluentBuilder as _;

use crate::field_extensions::{self, Extension};
use crate::text_field::{TextField, TextFieldStyle};
use crate::{ActiveTheme, FontMetrics};

/// A text field's height: 3 pixels of focus room around a 28 pixel body.
pub const FIELD_HEIGHT: f32 = 34.;
pub const FIELD_INSETS: f32 = 3.;
/// `DarculaTextFieldUI.getDefaultMargins` for a `DarculaTextBorderNew` field: (2, 9, 2, 6) inside
/// the insets.
pub(crate) fn field_margins() -> gpui::Edges<gpui::Pixels> {
    gpui::Edges { top: px(2.), left: px(9.), bottom: px(2.), right: px(6.) }
}

/// `JBTextField(columns)`'s preferred width: the columns of "m" and the focus room (IntelliJ's
/// four-column field is 50 pixels, its six-column one 72).
pub fn field_width(columns: usize, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let m = f32::from(crate::text_metrics::java_string_width("m", &font, theme.ui_font_size, window));
    (columns as f32 * m + 2. * FIELD_INSETS).max(49.)
}

/// The style of a form's text field.
pub fn field_style(cx: &App) -> TextFieldStyle {
    let theme = cx.theme();
    TextFieldStyle {
        font: crate::fonts::ui_font(&theme.ui_font_family),
        font_size: theme.ui_font_size,
        color: theme.color_or("TextField.foreground", 0xD1D3D9),
        // A field's empty text (`StatusText`'s grayed attributes): the info color.
        placeholder_color: theme.color_or("Component.infoForeground", 0x73767C),
        selection: theme.color_or("TextField.selectionBackground", 0x2A4371),
        caret: theme.color_or("TextField.caretForeground", 0xBBBBBB),
        top_aligned: false,
        placeholder: crate::text_field::PlaceholderShows::Always,
    }
}

/// `DarculaUIUtil.Outline`: a field's validation state (`JComponent.outline`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outline {
    Error,
    Warning,
}

/// `Outline.setGraphicsColor`: the ring a field paints, a validation outline in its colors focused
/// or not, otherwise the focus ring while focused.
pub fn outline_ring(outline: Option<Outline>, focused: bool, cx: &App) -> Option<gpui::Hsla> {
    let theme = cx.theme();
    match outline {
        Some(Outline::Error) if focused => Some(theme.color_or("Component.errorFocusColor", 0xE55765)),
        Some(Outline::Error) => Some(theme.color_or("Component.inactiveErrorFocusColor", 0x8C3A42)),
        Some(Outline::Warning) if focused => Some(theme.color_or("Component.warningFocusColor", 0xE2A53A)),
        Some(Outline::Warning) => Some(theme.color_or("Component.inactiveWarningFocusColor", 0x86661C)),
        None => focused.then(|| theme.color_or("Component.focusColor", 0x3871E1)),
    }
}

/// A text field with its border: a one pixel ring inside the focus room, two pixels in the focus
/// color when focused, filled with the field's background.
#[derive(IntoElement)]
pub struct BorderedField {
    field: Entity<TextField>,
    width: f32,
    /// Its extensions (`ExtendableTextField`), such as a browse button's folder or a search
    /// field's magnifier.
    extensions: Vec<Extension>,
    font: Option<Font>,
    /// Where the text area starts and how far before the right edge it ends.
    text_insets: Option<(f32, f32)>,
    /// A background other than the text field's, such as a search field's with no matches.
    background: Option<gpui::Hsla>,
    outline: Option<Outline>,
    enabled: bool,
}

impl BorderedField {
    pub fn new(field: Entity<TextField>, width: f32) -> Self {
        Self { field, width, extensions: Vec::new(), font: None, text_insets: None, background: None, outline: None, enabled: true }
    }

    /// A disabled field (`DarculaTextFieldUI.paintDarculaBackground` paints no background for
    /// it, and `paintComponentBorder` its outline in `Component.disabledBorderColor`).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// A validation outline in place of the border (`JComponent.outline`).
    pub fn outline(mut self, outline: Option<Outline>) -> Self {
        self.outline = outline;
        self
    }

    pub fn text_insets(mut self, left: f32, right: f32) -> Self {
        self.text_insets = Some((left, right));
        self
    }

    /// A button extension (`Extension.create`) with `icon`, such as a browse button's folder.
    pub fn extension(mut self, icon: impl Into<SharedString>) -> Self {
        self.extensions.push(Extension::button(icon));
        self
    }

    /// An extension of any kind, laid out after those added before it.
    pub fn with_extension(mut self, extension: Extension) -> Self {
        self.extensions.push(extension);
        self
    }

    pub fn background(mut self, background: gpui::Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// The text in another font, such as the editor's for an expandable field.
    pub fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }
}

impl RenderOnce for BorderedField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.field.read(cx).has_focus(window);
        let mut style = field_style(cx);
        if let Some(font) = self.font.clone() {
            style.font = font;
        }
        self.field.update(cx, |field, _| field.set_style(style));
        let layout = field_extensions::layout(self.width, FIELD_HEIGHT, FIELD_INSETS, field_margins(), &self.extensions);
        let (text_x, text_right) = self.text_insets.unwrap_or((layout.text_left, layout.text_right));
        let theme = cx.theme();
        let width = self.width;
        let ring = if let Some(color) = outline_ring(self.outline.filter(|_| self.enabled), focused, cx) {
            div()
                .absolute()
                .left(px(FIELD_INSETS - 1.))
                .top(px(FIELD_INSETS - 1.))
                .w(px(width - 2. * FIELD_INSETS + 2.))
                .h(px(30.))
                .border_2()
                .border_color(color)
        } else {
            div()
                .absolute()
                .left(px(FIELD_INSETS))
                .top(px(FIELD_INSETS))
                .w(px(width - 2. * FIELD_INSETS))
                .h(px(28.))
                .border_1()
                .border_color(if self.enabled {
                    theme.color_or("Component.borderColor", 0x40434A)
                } else {
                    theme.color_or("Component.disabledBorderColor", 0x393B40)
                })
        };
        let field = self.field.clone();
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(FIELD_HEIGHT))
            .child(
                div()
                    .absolute()
                    .left(px(FIELD_INSETS))
                    .top(px(FIELD_INSETS))
                    .w(px(width - 2. * FIELD_INSETS))
                    .h(px(28.))
                    .rounded(px(4.))
                    .when(self.enabled, |body| {
                        body.bg(self.background.unwrap_or_else(|| theme.color_or("TextField.background", 0x191A1C)))
                    }),
            )
            .child(ring.rounded(px(4.)))
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(px(FIELD_INSETS))
                    .w(px((width - text_x - text_right).max(0.)))
                    .h(px(28.))
                    .child(field.clone()),
            )
            .children(
                self.extensions.iter().zip(&layout.holders).enumerate().filter_map(|(index, (extension, holder))| {
                    field_extensions::render_holder(("field-extension", index), extension, *holder)
                }),
            )
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| TextField::focus(&field, window, cx))
    }
}

/// A number spinner (`JBIntSpinner` with `DarculaSpinnerUI`): a text field with its number at
/// the right, and the arrow buttons' area at the field's right end, set off by a line, with an
/// up and a down triangle that step the number within its range.
#[derive(IntoElement)]
pub struct Spinner {
    field: Entity<TextField>,
    min: i64,
    max: i64,
    enabled: bool,
}

/// `DarculaSpinnerUI.ARROW_WIDTH` and `ARROW_HEIGHT`.
const ARROW_WIDTH: f32 = 9.;
const ARROW_HEIGHT: f32 = 5.;

impl Spinner {
    pub fn new(field: Entity<TextField>, min: i64, max: i64) -> Self {
        Self { field, min, max, enabled: true }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The arrow buttons' width: `Component.arrowAreaWidth` and the right inset.
    pub fn arrows_width(cx: &App) -> f32 {
        cx.theme().int("Component.arrowAreaWidth", 23) as f32 + FIELD_INSETS
    }

    /// The preferred width (`getSizeWithButtons`): the insets, the editor's margins (5 each side),
    /// its columns of "m" for the largest number, and the arrow buttons.
    pub fn width(max: i64, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let m = f32::from(crate::text_metrics::java_string_width("m", &font, theme.ui_font_size, window));
        // `JBIntSpinner`: four at least.
        let columns = max.to_string().len().max(4) as f32;
        FIELD_INSETS + 5. + columns * m + 5. + Self::arrows_width(cx)
    }
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let max = self.max;
        let width = Self::width(max, window, cx);
        let arrows = Self::arrows_width(cx);
        let theme = cx.theme();
        let outline = theme.color_or("Component.borderColor", 0x40434A);
        // The area's background (`ComboBox.ArrowButton.background`) is the field's in the New UI
        // themes, so only the line and the triangles are painted.
        let arrow = if self.enabled {
            theme.color_or("ComboBox.ArrowButton.iconColor", 0x6F737A)
        } else {
            theme.color_or("ComboBox.ArrowButton.disabledIconColor", 0x5A5D63)
        };
        self.field.update(cx, |field, _| field.set_align_right(true));
        let step = |delta: i64| {
            let field = self.field.clone();
            let (min, max) = (self.min, self.max);
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                field.update(cx, |field, cx| {
                    let value = field.text().trim().parse::<i64>().unwrap_or(min);
                    field.set_text(&(value + delta).clamp(min, max).to_string(), cx);
                });
            }
        };
        // The arrow buttons (`layout`): the upper one from 1 pixel down to the middle, the lower
        // one from there; each paints the side line and its triangle (`paintTriangle`).
        let height = FIELD_HEIGHT;
        let x = width - arrows;
        let enabled = self.enabled;
        let arrows_canvas = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let origin = bounds.origin;
                let (bw, lw) = (2., 1.);
                let half = (height / 2.).floor();
                // The side line, from the border's inside at the top to its inside at the bottom.
                let top = 1. + bw + lw;
                let bottom = half + (height - half - 1.) - (bw + lw);
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(point(origin.x + px(x), origin.y + px(top)), gpui::size(px(lw), px(bottom - top))),
                    outline,
                ));
                let arrow_x = ((arrows - FIELD_INSETS - ARROW_WIDTH) / 2.).floor();
                let triangle = |base_y: f32, apex_y: f32, window: &mut Window| {
                    let mut path = PathBuilder::fill();
                    path.move_to(point(origin.x + px(x + arrow_x), origin.y + px(base_y)));
                    path.line_to(point(origin.x + px(x + arrow_x + ARROW_WIDTH), origin.y + px(base_y)));
                    path.line_to(point(origin.x + px(x + arrow_x + ARROW_WIDTH / 2.), origin.y + px(apex_y)));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, arrow);
                    }
                };
                // The upper triangle's base 2 pixels above its button's bottom, the lower one's 2
                // below its top.
                let up_base = 1. + half - 2.;
                triangle(up_base, up_base - ARROW_HEIGHT, window);
                let down_base = half + 2.;
                triangle(down_base, down_base + ARROW_HEIGHT, window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            // The editor: 5 pixel margins inside the insets, ending before the arrows.
            .child(BorderedField::new(self.field.clone(), width).text_insets(FIELD_INSETS + 5., arrows + 5.))
            .child(arrows_canvas)
            .when(enabled, |spinner| {
                spinner
                    .child(
                        div().id("spinner-up").absolute().left(px(x)).top(px(1.)).w(px(arrows)).h(px(height / 2. - 1.)).on_click(step(1)),
                    )
                    .child(
                        div()
                            .id("spinner-down")
                            .absolute()
                            .left(px(x))
                            .top(px(height / 2.))
                            .w(px(arrows))
                            .h(px(height / 2.))
                            .on_click(step(-1)),
                    )
            })
    }
}

/// The context help icon (`ContextHelpLabel`), 16 pixels.
pub fn context_help() -> AnyElement {
    div().flex_none().size(px(16.)).child(crate::icon("expui/general/questionMark.svg")).into_any_element()
}

/// `ContextHelpLabel.create`: that icon with a tooltip.
pub fn context_help_for(id: &'static str, description: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyElement {
    use crate::help_tooltip::{Alignment, HelpTooltip};
    let tooltip = HelpTooltip::new("").description(description).location(Alignment::HelpButton);
    tooltip.install_on(div().id(id).relative().child(context_help()), id, window, cx).into_any_element()
}

/// Text placed on a baseline, in the UI font at `size`.
pub fn text_at(text: impl Into<SharedString>, x: f32, baseline: i32, size: gpui::Pixels, color: gpui::Hsla, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
    div()
        .absolute()
        .left(px(x))
        .top(metrics.top_for_baseline(baseline))
        .h(metrics.line_height())
        .line_height(metrics.line_height())
        .font(crate::fonts::ui_font(&theme.ui_font_family))
        .text_size(size)
        .text_color(color)
        .whitespace_nowrap()
        .child(text.into())
}
