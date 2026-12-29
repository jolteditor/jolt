// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaNewUIUtil.kt
// - platform/platform-api/src/com/intellij/ui/components/ActionLink.kt (DefaultLinkButtonUI)
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/DslLabel.kt (comments)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java (extensions)

//! The small parts of settings forms: a bordered text field (`DarculaTextFieldUI`), the context
//! help icon, a link (`ActionLink`), a comment (`DslLabel`) and a plain label, each with the size
//! and baseline the Kotlin UI DSL lays them out by.

use gpui::{
    AnyElement, App, Entity, Font, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px,
};

use gpui::prelude::FluentBuilder as _;

use crate::field_extensions::{self, Extension};
use crate::help_tooltip::HelpTooltip;
use crate::search_history::SearchHistory;
use crate::text_field::{TextField, TextFieldStyle};
use crate::{ActiveTheme, FontMetrics};

/// A text field's height: `TextField.minimumSize`'s with the focus room (`DarculaTextFieldUI.getMinimumHeight`).
pub fn field_height(cx: &App) -> f32 {
    f32::from(cx.theme().size("TextField.minimumSize", crate::Size::new(49, 24)).height) + 2. * FIELD_INSETS
}
pub const FIELD_INSETS: f32 = 3.;
/// `DarculaTextFieldUI.getDefaultMargins` for a `DarculaTextBorderNew` field: (2, 9, 2, 6) inside
/// the insets.
pub(crate) fn field_margins() -> gpui::Edges<gpui::Pixels> {
    gpui::Edges { top: px(2.), left: px(9.), bottom: px(2.), right: px(6.) }
}

/// The preferred width of a text field without columns whose text is `text` wide: the text's with the insets, the margins and room
/// for the caret (`BasicTextUI.getPreferredSize`), and at least the theme's.
pub fn width_around(text: f32, cx: &App) -> f32 {
    const CARET: f32 = 1.;
    let least = f32::from(cx.theme().size("TextField.minimumSize", crate::Size::new(49, 24)).width);
    let margins = field_margins();
    (text + 2. * FIELD_INSETS + f32::from(margins.left + margins.right) + CARET).max(least)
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
        // `TextComponentEmptyText.isStatusVisible`.
        placeholder: crate::text_field::PlaceholderShows::Unfocused,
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
    /// A look of the text other than a form field's.
    style: Option<TextFieldStyle>,
    /// Where the text area starts and how far before the right edge it ends.
    text_insets: Option<(f32, f32)>,
    /// A background other than the text field's, such as a search field's with no matches.
    background: Option<gpui::Hsla>,
    /// See [`Self::forced_background`].
    forces_background: bool,
    outline: Option<Outline>,
    /// None leaves it to the field.
    enabled: Option<bool>,
    editable: bool,
    history: Option<Entity<SearchHistory>>,
    tooltip: Option<HelpTooltip>,
}

impl BorderedField {
    pub fn new(field: Entity<TextField>, width: f32) -> Self {
        Self {
            field,
            width,
            extensions: Vec::new(),
            font: None,
            style: None,
            text_insets: None,
            background: None,
            forces_background: false,
            outline: None,
            enabled: None,
            editable: true,
            history: None,
            tooltip: None,
        }
    }

    /// The field's tooltip (`setToolTipText`), but over an extension that has its own.
    pub fn tooltip(mut self, tooltip: Option<HelpTooltip>) -> Self {
        self.tooltip = tooltip;
        self
    }

    /// A search field's icon before the text (`SearchTextField`), which lists what was searched for before.
    pub fn history(mut self, history: &Entity<SearchHistory>, cx: &App) -> Self {
        self.history = Some(history.clone());
        self.with_extension(SearchHistory::icon(cx))
    }

    /// A field that is only read (`JTextComponent.setEditable`) looks like a disabled one but for its text.
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// A disabled field (`DarculaTextFieldUI.paintDarculaBackground` paints no background for
    /// it, and `paintComponentBorder` its outline in `Component.disabledBorderColor`).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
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

    /// An extension, laid out after those added before it.
    pub fn with_extension(mut self, extension: Extension) -> Self {
        self.extensions.push(extension);
        self
    }

    pub fn background(mut self, background: gpui::Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// A background that a field has too that is disabled or not editable (`JBTextField.IS_FORCE_INNER_BACKGROUND_PAINT`).
    pub fn forced_background(mut self, background: gpui::Hsla) -> Self {
        self.forces_background = true;
        self.background(background)
    }

    /// The text in another font, such as the editor's for an expandable field.
    pub fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }

    pub fn style(mut self, style: TextFieldStyle) -> Self {
        self.style = Some(style);
        self
    }
}

impl RenderOnce for BorderedField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.field.read(cx).has_focus(window);
        if let Some(enabled) = self.enabled {
            self.field.update(cx, |field, cx| field.set_enabled(enabled, cx));
        }
        let enabled = self.field.read(cx).is_enabled();
        let mut style = self.style.clone().unwrap_or_else(|| field_style(cx));
        if let Some(font) = self.font.clone() {
            style.font = font;
        }
        let body_height = field_height(cx) - 2. * FIELD_INSETS;
        let radius = px(cx.theme().int("Component.arc", 8) as f32 / 2.);
        let layout = field_extensions::layout(self.width, field_height(cx), FIELD_INSETS, field_margins(), &self.extensions);
        let (text_x, text_right) = self.text_insets.unwrap_or((layout.text_left, layout.text_right));
        // A field placed in another component, a spinner's, has Swing's own caret, which knows no margin.
        let left_margin = if self.text_insets.is_some() { 0. } else { text_x - FIELD_INSETS };
        self.field.update(cx, |field, _| {
            field.set_style(style);
            field.set_left_margin(px(left_margin));
        });
        let theme = cx.theme();
        let width = self.width;
        let takes_text = enabled && self.editable;
        let ring = if let Some(color) = outline_ring(self.outline.filter(|_| enabled), focused, cx) {
            div()
                .absolute()
                .left(px(FIELD_INSETS - 1.))
                .top(px(FIELD_INSETS - 1.))
                .w(px(width - 2. * FIELD_INSETS + 2.))
                .h(px(body_height + 2.))
                .border_2()
                .border_color(color)
        } else {
            div()
                .absolute()
                .left(px(FIELD_INSETS))
                .top(px(FIELD_INSETS))
                .w(px(width - 2. * FIELD_INSETS))
                .h(px(body_height))
                .border_1()
                .border_color(if takes_text {
                    theme.color_or("Component.borderColor", 0x40434A)
                } else {
                    theme.color_or("Component.disabledBorderColor", 0x393B40)
                })
        };
        // Each field's extensions have a focus and a tooltip of their own.
        let id = gpui::ElementId::from(("field-extension", self.field.entity_id()));
        let field = self.field.clone();
        let tip = gpui::ElementId::from(("field-tooltip", self.field.entity_id()));
        let mut extensions = self.extensions;
        if !enabled {
            // `TextFieldWithPopupHandlerUI.getToolTipText`; the buttons keep theirs.
            extensions.iter_mut().filter(|extension| !extension.focusable).for_each(|extension| extension.tooltip = None);
        }
        let element = div()
            .id(tip.clone())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(field_height(cx)))
            .child(
                // `DarculaNewUIUtil.fillInsideComponentBorder`: half a pixel in, so that it doesn't show past the line at the
                // corners.
                div()
                    .absolute()
                    .left(px(FIELD_INSETS + 0.5))
                    .top(px(FIELD_INSETS + 0.5))
                    .w(px(width - 2. * FIELD_INSETS - 1.))
                    .h(px(body_height - 1.))
                    .rounded(radius)
                    .when(takes_text || self.forces_background, |body| {
                        body.bg(self.background.unwrap_or_else(|| theme.color_or("TextField.background", 0x191A1C)))
                    }),
            )
            .child(ring.rounded(radius))
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(px(FIELD_INSETS))
                    .w(px((width - text_x - text_right).max(0.)))
                    .h(px(body_height))
                    .child(field.clone()),
            )
            .children(extensions.iter().zip(&layout.holders).enumerate().filter_map(|(index, (extension, holder))| {
                field_extensions::render_holder((id.clone(), index.to_string()), extension, *holder)
            }))
            .on_mouse_down(gpui::MouseButton::Left, {
                let field = field.clone();
                move |event, window, cx| TextField::press(&field, event, window, cx)
            });
        let element = TextField::takes_drops(&field, element);
        let element = match &self.history {
            Some(history) => SearchHistory::install(history, element),
            None => element,
        };
        match self.tooltip {
            Some(tooltip) => tooltip.of_component().install_on(element, tip, window, cx),
            None => element,
        }
    }
}

/// The context help icon (`ContextHelpLabel`), 16 pixels.
pub fn context_help() -> AnyElement {
    div().flex_none().size(px(16.)).child(crate::icon("expui/general/questionMark.svg")).into_any_element()
}

/// `ContextHelpLabel.create`: that icon with a tooltip.
pub fn context_help_for(id: &'static str, description: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyElement {
    titled_context_help(id, "", description, window, cx)
}

/// The same with a title over the text.
pub fn titled_context_help(
    id: impl Into<gpui::ElementId>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    use crate::help_tooltip::{Alignment, HelpTooltip};
    let id = id.into();
    let tooltip = HelpTooltip::new(title).description(description).never_hide_on_timeout().location(Alignment::HelpButton);
    tooltip.install_on(div().id(id.clone()).relative().child(context_help()), id, window, cx).into_any_element()
}

/// A label placed on a baseline, whose mnemonic, if its text has one, leads to the component after it.
pub fn label_at(text: impl Into<SharedString>, x: f32, baseline: i32, color: gpui::Hsla, cx: &App) -> AnyElement {
    let (text, mnemonic) = crate::mnemonic::split(text.into());
    let theme = cx.theme();
    let label = text_at(text.clone(), x, baseline, theme.ui_font_size, color, cx);
    let Some(index) = mnemonic else { return label.into_any_element() };
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let place = (0., baseline as f32 - f32::from(metrics.top_for_baseline(baseline)));
    crate::mnemonic::LetterLabel { label, text, index, place: Some(place), color, is_enabled: true }.into_any_element()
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
