// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/ui/branch/GitRefDialog.java
// - plugins/git4idea/backend/src/ui/branch/GitRefDialogUi.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/PanelBuilder.kt (buildLabelRow)

//! The dialog asking for a reference (`GitRefDialog`), as Checkout Tag or Revision opens it: the
//! message above a field that fills the panel (`label(message, LabelPosition.TOP)`,
//! `align(AlignX.FILL)`).

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement, Render, SharedString, Size, Styled,
    Window, div, px, size,
};
use jolt_editor::EditorTextField;
use jolt_ui::ActiveTheme;
use jolt_ui::form_layout::{Cell, Padding, Row, layout_dialog};
use jolt_ui::text_metrics::java_string_width;

pub(crate) struct RefDialog {
    message: SharedString,
    field: Entity<EditorTextField>,
}

impl RefDialog {
    pub fn new(message: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| EditorTextField::new("", window, cx));
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        Self { message: message.into(), field }
    }

    /// `getReference`: the text without whitespace around it.
    pub fn reference(&self, cx: &App) -> String {
        self.field.read(cx).text(cx).trim().to_owned()
    }

    pub fn focus(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }

    /// The label's row (`buildLabelRow`: the vertical component gap above, none below), then the
    /// field `width` wide, with the gaps above and below an `EditorTextField` asks for
    /// (`VerticalComponentGap.BOTH`, though it is a panel).
    fn rows(&self, width: f32, window: &Window, cx: &App) -> Vec<Row> {
        let padding = jolt_editor::text_field::VISUAL_PADDING;
        let height = EditorTextField::height(cx);
        let field = div().w(px(width)).h(px(height)).child(self.field.clone());
        let field = Cell::new(field, width, height, Padding::all(padding), Some(EditorTextField::baseline(cx)));
        vec![Row::new(vec![Cell::label(self.message.clone(), window, cx).no_bottom_gap()]), Row::new(vec![field])]
    }

    /// The panel's preferred size: as wide as the label, the field filling it with its focus room.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let (_, width, height) = layout_dialog(self.rows(self.field_width(window, cx), window, cx), window, cx);
        size(width, height)
    }

    fn field_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        f32::from(java_string_width(&self.message, &font, theme.ui_font_size, window)) + 2. * jolt_editor::text_field::VISUAL_PADDING
    }
}

impl Render for RefDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: Size<gpui::Pixels>, window, cx| {
            // The field takes what the window has more than the label needs.
            let extra = f32::from(area.width) - this.preferred_size(window, cx).width;
            let width = this.field_width(window, cx) + extra.max(0.);
            let (form, _, _) = layout_dialog(this.rows(width, window, cx), window, cx);
            div().size_full().child(form)
        }))
    }
}
