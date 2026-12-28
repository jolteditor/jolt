// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/components/SearchFieldWithExtension.kt
// - platform/platform-api/src/com/intellij/ui/SearchTextField.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java (getDefaultMargins)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextBorder.java (getBorderInsets)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaNewUIUtil.kt (paintComponentBorder)

//! `SearchFieldWithExtension`: a search field (`SearchTextField`, its search icon, with the history
//! arrow when it keeps a history, and its placeholder) and an extension at its right end, such as
//! the log's text filter options, in one bordered box.

use gpui::{AnyElement, App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled, Window, div, prelude::*, px};

use crate::ActiveTheme as _;
use crate::field_extensions::{self, Extension};
use crate::search_history::SearchHistory;
use crate::text_field::TextField;
use crate::text_metrics::FontMetrics;

/// The component's border insets (`DarculaTextBorder.getBorderInsets`): the box is drawn this far in.
pub const BORDER_INSET: f32 = 3.;
/// `SearchTextField`'s height in the New UI: `TextField.minimumSize`'s, without insets.
pub fn field_height(cx: &App) -> f32 {
    cx.theme().size("TextField.minimumSize", crate::Size::new(49, 24)).height.into()
}
/// The content panel's insets, 1 around (`verticalContentInset` and the sides), where the box's
/// border runs.
pub const CONTENT_INSET: f32 = 1.;
/// The whole component's height: the box (the field and its content insets) and the border insets
/// around it.
pub fn height(cx: &App) -> f32 {
    field_height(cx) + 2. * CONTENT_INSET + 2. * BORDER_INSET
}

/// `SearchTextField`'s columns (`setColumns(15)`).
const COLUMNS: f32 = 15.;

/// The search field's preferred width: `JTextField.getPreferredSize` makes a field with columns as
/// wide as that many 'm's (`getColumnWidth`), its empty border adding nothing.
pub fn field_preferred_width(window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    COLUMNS * f32::from(crate::text_metrics::java_string_width("m", &font, theme.ui_font_size, window))
}

/// The component's preferred width with an extension `extension` wide (`BorderLayout`: the
/// field, the extension, the insets).
pub fn preferred_width(extension: f32, window: &Window, cx: &App) -> f32 {
    2. * BORDER_INSET + 2. * CONTENT_INSET + field_preferred_width(window, cx) + extension
}

/// The component's least width with a field at least `field` wide, or as any is (`DarculaTextFieldUI`'s `TextField.minimumSize`).
pub fn least_width(field: Option<f32>, extension: f32, cx: &App) -> f32 {
    let field = field.unwrap_or_else(|| cx.theme().size("TextField.minimumSize", crate::Size::new(49, 24)).width.into());
    2. * BORDER_INSET + 2. * CONTENT_INSET + field + extension
}

/// The text field's default margins (`DarculaTextFieldUI.getDefaultMargins` for a field whose
/// border is not a `DarculaTextBorderNew`: `SearchFieldWithExtension` empties it).
pub(crate) fn margins() -> gpui::Edges<gpui::Pixels> {
    gpui::Edges { top: px(2.), left: px(6.), bottom: px(2.), right: px(6.) }
}

/// Where the extension at `index` sits in the text field (`getExtensionIconBounds`), one after the
/// text from the field's right edge.
pub fn extension_bounds(field_height: f32, extensions: &[Extension], index: usize) -> field_extensions::Holder {
    field_extensions::layout(0., field_height, 0., margins(), extensions).holders[index]
}

/// What the clear icon does after emptying the field.
type ClearHandler = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SearchFieldWithExtension {
    placeholder: SharedString,
    history: Option<gpui::Entity<SearchHistory>>,
    extension: Vec<AnyElement>,
    editor: Option<gpui::Entity<TextField>>,
    /// Run after the clear icon empties the field (`SearchTextField.onFieldCleared`).
    on_clear: Option<ClearHandler>,
    background: Option<gpui::Hsla>,
    /// The text field's height (`SearchTextField`'s 28 unless set).
    field_height: Option<f32>,
    /// The field's extensions in their order (`setExtensions`), in place of the search icon and
    /// the clear button of a `SearchTextField`.
    extensions: Option<Vec<Extension>>,
    /// The text field's tooltip (`setToolTipText` on the text editor), which the New UI shows as
    /// a `HelpTooltip`.
    tooltip: Option<crate::help_tooltip::HelpTooltip>,
}

impl SearchFieldWithExtension {
    /// The text field's tooltip.
    pub fn tooltip(mut self, tooltip: crate::help_tooltip::HelpTooltip) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    pub fn new(placeholder: impl Into<SharedString>) -> Self {
        Self {
            placeholder: placeholder.into(),
            history: None,
            on_clear: None,
            extension: Vec::new(),
            editor: None,
            background: None,
            field_height: None,
            extensions: None,
            tooltip: None,
        }
    }

    /// A text field `height` tall (an `ExtendableSearchTextField` is at least 29).
    pub fn field_height(mut self, height: f32) -> Self {
        self.field_height = Some(height);
        self
    }

    /// The field's own extensions, laid out in this order (`ExtendableTextField.setExtensions`).
    pub fn extensions(mut self, extensions: Vec<Extension>) -> Self {
        self.extensions = Some(extensions);
        self
    }

    /// The field's text editor (`SearchTextField.getTextEditor`): typed into in the text area, the
    /// placeholder showing while it is empty, and the clear icon after the text while it isn't.
    pub fn editor(mut self, editor: gpui::Entity<TextField>) -> Self {
        self.editor = Some(editor);
        self
    }

    /// `SearchFieldWithExtension(field, bgColor)`: a background of its own, where the text field's
    /// is the default (`fixedBackground`).
    pub fn background(mut self, background: gpui::Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// What the clear icon does after emptying the field (`SearchTextField.onFieldCleared`).
    pub fn on_clear(mut self, on_clear: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_clear = Some(std::rc::Rc::new(on_clear));
        self
    }

    /// What was searched for in the field before, which its icon lists.
    pub fn history(mut self, history: &gpui::Entity<SearchHistory>) -> Self {
        self.history = Some(history.clone());
        self
    }

    /// The components at the field's right end.
    pub fn extension(mut self, element: impl IntoElement) -> Self {
        self.extension.push(element.into_any_element());
        self
    }
}

impl RenderOnce for SearchFieldWithExtension {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // `SearchFieldWithExtension.hasFocus`: the text field's focus.
        let focused = self.editor.as_ref().is_some_and(|editor| editor.read(cx).has_focus(window));
        let metrics = FontMetrics::new(&cx.theme().ui_font_family, cx.theme().ui_font_size, gpui::FontWeight::NORMAL, cx);
        let field_height = self.field_height.unwrap_or_else(|| field_height(cx));
        // `FieldView.adjustAllocation`: the text's line centered in the text area, half the room above
        // it as an integer.
        let text_area = (field_height - f32::from(margins().top + margins().bottom)) as i32;
        let baseline = Some((text_area - metrics.height) / 2 + metrics.ascent);
        if let Some(editor) = self.editor.as_ref().filter(|editor| editor.read(cx).baseline() != baseline) {
            editor.update(cx, |editor, _| editor.set_baseline(baseline));
        }
        let theme = cx.theme();
        let border = theme.color_or("Component.borderColor", 0x40434A);
        // `DarculaSearchFieldWithExtensionBorder`: the text field's background inside the border.
        let background = self.background.or_else(|| theme.color_opt("TextField.background"));
        let radius = px(theme.int("Component.arc", 8) as f32 / 2.);
        let info = crate::current_theme::window::info_foreground(theme);
        // The field has no insets of its own; the box's border runs in its content insets.
        let search = if self.history.is_some() { SearchHistory::icon(cx) } else { Extension::search(false) };
        let text = self.editor.as_ref().map(|editor| editor.read(cx).text().to_owned()).unwrap_or_default();
        // `SearchTextField`'s clear extension, while there is text to clear.
        let on_clear = self.on_clear.clone();
        let clear = self.editor.clone().map(|editor| {
            Extension::clear(!text.is_empty(), move |window, cx| {
                editor.update(cx, |editor, cx| editor.set_text("", cx));
                window.focus(&gpui::Focusable::focus_handle(editor.read(cx), cx), cx);
                if let Some(on_clear) = &on_clear {
                    on_clear(window, cx);
                }
            })
        });
        // Laid out for a field 0 wide: an extension after the text is that far from the right edge.
        let own = self.extensions.clone();
        let extensions: Vec<Extension> = own.clone().unwrap_or_else(|| std::iter::once(search.clone()).chain(clear.clone()).collect());
        let layout = field_extensions::layout(0., field_height, 0., margins(), &extensions);
        let holder = layout.holders.first().copied();
        let margins = margins();
        let editor = self.editor.clone().map(|editor| {
            div().absolute().left(px(layout.text_left)).right(px(layout.text_right)).top(margins.top).bottom(margins.bottom).child(editor)
        });
        // The layout ran for a field 0 wide: an extension after the text sits that far from the
        // right edge.
        let clear_holder = clear
            .as_ref()
            .filter(|_| own.is_none())
            .and_then(|clear| field_extensions::render_holder("search-clear", clear, *layout.holders.get(1)?))
            .map(|holder| div().absolute().top_0().right_0().w(px(0.)).h_full().child(holder));
        let own_holders: Vec<AnyElement> = match &own {
            Some(own) => own
                .iter()
                .zip(&layout.holders)
                .enumerate()
                .filter_map(|(index, (extension, holder))| {
                    let element = field_extensions::render_holder(("search-extension", index), extension, *holder)?;
                    Some(if extension.before_text {
                        element
                    } else {
                        div().absolute().top_0().right_0().w(px(0.)).h_full().child(element).into_any_element()
                    })
                })
                .collect(),
            None => Vec::new(),
        };
        let defaults = own.is_none();
        // `DarculaSearchFieldWithExtensionBorder`: focused, `paintComponentBorder`'s focus ring (`BW`
        // wide, `Component.focusColor`) over the box's outline, inside the border insets.
        let arc = theme.int("Component.arc", 8) as f32;
        let focus_color = theme.color_or("Component.focusColor", 0x3871E1);
        let ring = focused.then(|| {
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let (x, y) = (f32::from(bounds.origin.x) + BORDER_INSET, f32::from(bounds.origin.y) + BORDER_INSET);
                    let (w, h) = (f32::from(bounds.size.width) - 2. * BORDER_INSET, f32::from(bounds.size.height) - 2. * BORDER_INSET);
                    let ring = crate::darcula::component_border(x, y, w, h, true, crate::darcula::BW, arc);
                    crate::java2d::fill_even_odd(&ring, focus_color, bounds, window, cx);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        let pressed = self.editor.clone();
        div()
            .relative()
            .size_full()
            .p(px(BORDER_INSET))
            .when_some(pressed, |field, editor| {
                TextField::takes_drops(&editor, field)
                    .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| TextField::press(&editor, event, window, cx))
            })
            .child(
                div()
                    .size_full()
                    .flex()
                    .rounded(radius)
                    .border_1()
                    .border_color(if focused { gpui::transparent_black() } else { border })
                    .when_some(background, |d, background| d.bg(background))
                    .child({
                        let field = div().id("search-field-text");
                        let field = match self.tooltip {
                            Some(tooltip) => tooltip.install_on(field, "search-field-tooltip", window, cx),
                            None => field,
                        };
                        let field = field.relative();
                        let field = match &self.history {
                            Some(history) => SearchHistory::install(history, field),
                            None => field,
                        };
                        field
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .when(defaults, |field| {
                                field.children(holder.and_then(|holder| field_extensions::render_holder("search-icon", &search, holder)))
                            })
                            .children(editor)
                            .when(defaults, |field| field.children(clear_holder))
                            .children(own_holders)
                            .when(text.is_empty(), |field| {
                                // The empty text (`TextComponentEmptyText`, a `StatusText`) as
                                // `TextField::set_empty_text` lays it out: a pixel into the text
                                // area, and inside the margin less the colored component's ipad, a
                                // pixel lower; clipped to the text area widened by that ipad
                                // (`getTextComponentBound`).
                                const IPAD_X: f32 = 2.;
                                field.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(px(layout.text_left - IPAD_X))
                                        .right(px(layout.text_right - IPAD_X))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(IPAD_X + 1.))
                                                .top(
                                                    metrics
                                                        .top_for_baseline(1 + metrics.colored_component_baseline(field_height as i32 - 2)),
                                                )
                                                .line_height(metrics.line_height())
                                                .whitespace_nowrap()
                                                .text_color(info)
                                                .child(self.placeholder),
                                        ),
                                )
                            })
                    })
                    .child(div().flex_none().h_full().flex().items_center().children(self.extension)),
            )
            // Painted after the fill inside it (`fillInsideComponentBorder`).
            .children(ring)
    }
}
