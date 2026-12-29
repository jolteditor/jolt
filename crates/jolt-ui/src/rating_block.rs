// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/feedback/src/com/intellij/platform/feedback/dialog/uiBlocks/RatingBlock.kt.

//! The part of a feedback dialog's form that asks for a rating (`RatingBlock`): what is rated, a hint under that if there is one, and
//! the stars. Where an answer is required, the dialog's button shows what is missing over the stars.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
};

use crate::form_layout::{Cell, MEDIUM_ROW_GAP, Row};
use crate::rating_field::{RatingChanged, RatingField};
use crate::validation_popup::ValidationTooltip;

/// `DEFAULT_COMMENT_WIDTH`.
const HINT_COLUMNS: usize = 70;

pub struct RatingBlock {
    label: SharedString,
    hint: Option<SharedString>,
    /// What to say without an answer, where one is required (`errorOnApply`).
    required: Option<SharedString>,
    field: Entity<RatingField>,
    /// The dialog's button was pressed (`DialogWrapper.startTrackingValidation`).
    is_checked: bool,
    error: ValidationTooltip,
}

impl RatingBlock {
    pub fn new(label: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| RatingField::new(window, cx));
        cx.subscribe(&field, |_, _, _: &RatingChanged, cx| cx.notify()).detach();
        cx.on_release(|this, cx| this.error.close(cx)).detach();
        Self { label: label.into(), hint: None, required: None, field, is_checked: false, error: ValidationTooltip::default() }
    }

    /// `setHint`.
    pub fn with_hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Asks for an answer with `message` ("Choose a rating").
    pub fn required(mut self, message: impl Into<SharedString>) -> Self {
        self.required = Some(message.into());
        self
    }

    pub fn field(&self) -> &Entity<RatingField> {
        &self.field
    }

    /// How many stars were given, 0 for none, when the dialog's button is pressed. None if some are required: the stars get the focus,
    /// and the error shows until there are some.
    pub fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let rating = self.field.read(cx).rating();
        self.is_checked = true;
        cx.notify();
        if self.required.is_some() && rating == 0 {
            window.focus(&self.field.focus_handle(cx), cx);
            return None;
        }
        Some(rating)
    }

    fn wrong(&self, cx: &App) -> Option<(String, bool)> {
        let message = self.required.as_ref().filter(|_| self.is_checked && self.field.read(cx).rating() == 0)?;
        Some((message.to_string(), false))
    }

    /// Its rows in the dialog's form.
    pub fn rows(&self, window: &Window, cx: &App) -> Vec<Row> {
        let error = self.error.over(self.wrong(cx), self.field.focus_handle(cx), "", 0.);
        let stars = div().relative().flex().child(error).child(self.field.clone()).into_any_element();
        let stars = Row::new(vec![Cell::new(stars, RatingField::WIDTH, RatingField::HEIGHT, Default::default(), None)]);
        let mut label = Cell::bold_label(self.label.clone(), window, cx);
        // `LabelPosition.TOP`: right over the stars' own gap.
        label = if self.hint.is_none() { label.no_bottom_gap() } else { label };
        let hint = self.hint.as_ref().map(|hint| Row::row_comment(hint, HINT_COLUMNS, window, cx));
        std::iter::once(Row::new(vec![label])).chain(hint).chain([stars.bottom_gap(MEDIUM_ROW_GAP)]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dialog with only this in it.
    struct Form(Entity<RatingBlock>);

    impl gpui::Render for Form {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let rows = self.0.read(cx).rows(window, cx);
            crate::form_layout::layout(rows, None, window, cx).0
        }
    }

    #[gpui::test]
    fn a_required_rating_is_asked_for_until_it_is_given(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (form, mut cx) = cx.add_window_view(|window, cx| {
            Form(cx.new(|cx| RatingBlock::new("Rate it", window, cx).with_hint("As it is now").required("Choose a rating")))
        });
        let cx = &mut cx;
        let block = form.read_with(cx, |form, _| form.0.clone());
        let apply = |cx: &mut gpui::VisualTestContext| {
            let given = block.update_in(cx, |block, window, cx| block.apply(window, cx));
            (given, shows_error(&block, cx))
        };
        assert!(!shows_error(&block, cx));
        assert_eq!(apply(cx), (None, true));
        // The stars have the focus.
        cx.simulate_keystrokes("4 enter");
        assert!(!shows_error(&block, cx));
        assert_eq!(apply(cx), (Some(4), false));
        // Taken back, it is asked for again.
        cx.simulate_keystrokes("enter");
        assert!(shows_error(&block, cx));
    }

    fn shows_error(block: &Entity<RatingBlock>, cx: &mut gpui::VisualTestContext) -> bool {
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        block.read_with(cx, |block, _| block.error.popup_bounds().is_some())
    }
}
