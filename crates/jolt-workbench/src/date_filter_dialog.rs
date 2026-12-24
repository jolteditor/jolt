// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/versionBrowser/DateFilterComponent.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/versionBrowser/StandardVersionFilterComponent.java (updatePair)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/DateFilterPopupComponent.java (SelectAction)

//! The Date filter's Select… dialog ("Select Period"): an After and a Before check box, each with
//! a date picker it enables.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px, size};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::date_picker::DatePicker;

/// VcsBundle `checkbox.show.changes.after.date` and `checkbox.show.changes.before.date`.
const AFTER: &str = "After";
const BEFORE: &str = "Before";

/// `DateFilterComponent`'s panel.
pub(crate) struct DateFilterContent {
    use_after: bool,
    use_before: bool,
    /// The dates the pickers start with: the filter's, else the moment the dialog opens.
    initial: (i64, i64),
    /// The pickers, made in the dialog's window as it first renders.
    pickers: Option<(Entity<DatePicker>, Entity<DatePicker>)>,
}

/// JGoodies Forms' dialog units as pixels: a quarter of the font's base unit, the width of "X"
/// (`DefaultUnitConverter`), rounded.
fn dlu(units: f32, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let base = f32::from(jolt_ui::text_metrics::java_string_width("X", &font, theme.ui_font_size, window));
    (units * base / 4.).round()
}

impl DateFilterContent {
    /// The panel for `after` and `before` (`setAfter`, `setBefore`: a set date checks its box);
    /// the pickers of unset ones hold the moment the dialog opens.
    pub(crate) fn new(after: Option<i64>, before: Option<i64>) -> Self {
        let now = chrono::Local::now().timestamp_millis();
        Self {
            use_after: after.is_some(),
            use_before: before.is_some(),
            initial: (after.unwrap_or(now), before.unwrap_or(now)),
            pickers: None,
        }
    }

    fn pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (Entity<DatePicker>, Entity<DatePicker>) {
        if self.pickers.is_none() {
            let mut picker = |date: i64, enabled: bool| {
                cx.new(|cx| {
                    let mut picker = DatePicker::new(date, window, cx);
                    // `updateAllEnabled(null)`.
                    picker.set_enabled(enabled, cx);
                    picker
                })
            };
            let after = picker(self.initial.0, self.use_after);
            let before = picker(self.initial.1, self.use_before);
            self.pickers = Some((after, before));
        }
        self.pickers.clone().expect("made above")
    }

    /// The dates of the checked boxes (`getAfter`, `getBefore`).
    pub(crate) fn dates(&self, cx: &App) -> (Option<i64>, Option<i64>) {
        let Some((after, before)) = &self.pickers else { return (None, None) };
        let date = |used: bool, picker: &Entity<DatePicker>| used.then(|| picker.read(cx).date()).flatten();
        (date(self.use_after, after), date(self.use_before, before))
    }

    /// The columns (`FormLayout`: "fill:d, 4dlu, fill:max(d;4px):grow, 4dlu, fill:d, 6dlu,
    /// fill:max(d;4px):grow", the pickers' columns a group of equal widths).
    fn columns(&self, window: &Window, cx: &App) -> [f32; 7] {
        let picker = |date: i64| {
            let (field, button) = DatePicker::preferred_width(date, window, cx);
            field + button
        };
        let pickers = picker(self.initial.0).max(picker(self.initial.1));
        [
            CheckBox::width(AFTER, window, cx),
            dlu(4., window, cx),
            pickers,
            dlu(4., window, cx),
            CheckBox::width(BEFORE, window, cx),
            dlu(6., window, cx),
            pickers,
        ]
    }

    /// The panel's preferred size: the columns, and the row as tall as a picker's field.
    pub(crate) fn preferred_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        size(self.columns(window, cx).iter().sum(), jolt_ui::form::field_height(cx))
    }

    /// `updatePair`: a box enables its picker, and checking it focuses the picker's field.
    fn toggle(&mut self, after: bool, checked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (after_picker, before_picker) = self.pickers(window, cx);
        let picker = if after {
            self.use_after = checked;
            after_picker
        } else {
            self.use_before = checked;
            before_picker
        };
        picker.update(cx, |picker, cx| picker.set_enabled(checked, cx));
        if checked {
            let focus = picker.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }
}

impl Render for DateFilterContent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (after_picker, before_picker) = self.pickers(window, cx);
        let columns = self.columns(window, cx);
        let lefts: Vec<f32> = columns.iter().scan(0., |x, width| Some(std::mem::replace(x, *x + width))).collect();
        let height = jolt_ui::form::field_height(cx);
        // "center:d:grow": the check boxes centered in the row.
        let box_top = ((height - checkbox::HEIGHT) / 2.).floor();
        let view = cx.entity().downgrade();
        let check = |id: &'static str, label: &'static str, checked: bool, after: bool, left: f32| {
            let view = view.clone();
            div().absolute().left(px(left)).top(px(box_top)).child(CheckBox::new(id, label, checked).on_toggle(
                move |checked, window, cx| {
                    view.update(cx, |this, cx| this.toggle(after, checked, window, cx)).ok();
                },
            ))
        };
        div()
            .relative()
            .w(px(columns.iter().sum()))
            .h(px(height))
            .child(check("date-filter-after", AFTER, self.use_after, true, lefts[0]))
            .child(div().absolute().left(px(lefts[2])).top_0().child(after_picker))
            .child(check("date-filter-before", BEFORE, self.use_before, false, lefts[4]))
            .child(div().absolute().left(px(lefts[6])).top_0().child(before_picker))
    }
}

/// `SelectAction.actionPerformed`: the dialog with the filter's dates; OK sets the filter to the
/// checked dates when there are any.
pub(crate) fn show(
    after: Option<i64>,
    before: Option<i64>,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl FnOnce(Option<i64>, Option<i64>, &mut App) + 'static,
) {
    let content = cx.new(|_| DateFilterContent::new(after, before));
    let content_size = content.read(cx).preferred_size(window, cx);
    let read = content.clone();
    let options = jolt_ui::dialog::DialogOptions {
        // `DialogBuilder` with only `addOkAction`.
        title: "Select Period".into(),
        content: content.into(),
        content_size,
        content_min_size: None,
        buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
        help: false,
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        focus: None,
        error: None,
        before_close: None,
    };
    jolt_ui::dialog::DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            if matches!(result, jolt_ui::dialog::DialogResult::Button(0)) {
                let (after, before) = read.read(cx).dates(cx);
                if after.is_some() || before.is_some() {
                    on_ok(after, before, cx);
                }
            }
        },
        cx,
    );
}
