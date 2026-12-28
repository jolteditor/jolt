// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/versionBrowser/DateFilterComponent.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/versionBrowser/StandardVersionFilterComponent.java (updatePair)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/DateFilterPopupComponent.java (SelectAction)

//! The Date filter's Select… dialog ("Select Period"): an After and a Before check box, each with
//! a date picker it enables.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Size, Styled, Window, div, px, size};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::date_picker::DatePicker;

/// VcsBundle `checkbox.show.changes.after.date` and `checkbox.show.changes.before.date`.
const AFTER: &str = "\u{1B}After";
const BEFORE: &str = "\u{1B}Before";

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
    /// fill:max(d;4px):grow", the pickers' columns a group of equal widths) with pickers `pickers` wide.
    fn columns(pickers: (f32, f32), window: &Window, cx: &App) -> [f32; 7] {
        [
            CheckBox::width(AFTER, window, cx),
            dlu(4., window, cx),
            pickers.0,
            dlu(4., window, cx),
            CheckBox::width(BEFORE, window, cx),
            dlu(6., window, cx),
            pickers.1,
        ]
    }

    /// The width both pickers ask for.
    fn preferred_pickers(&self, window: &Window, cx: &App) -> f32 {
        let picker = |date: i64| {
            let (field, button) = DatePicker::preferred_width(date, window, cx);
            field + button
        };
        picker(self.initial.0).max(picker(self.initial.1))
    }

    fn size_with(pickers: f32, window: &Window, cx: &App) -> Size<f32> {
        size(Self::columns((pickers, pickers), window, cx).iter().sum(), jolt_ui::form::field_height(cx))
    }

    /// The panel's least size: the pickers' (`FormLayout.compressedSizes`).
    pub(crate) fn minimum_size(window: &Window, cx: &App) -> Size<f32> {
        Self::size_with(DatePicker::minimum_width(window, cx), window, cx)
    }

    /// The panel's preferred size: the columns, and the row as tall as a picker's field.
    pub(crate) fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        Self::size_with(self.preferred_pickers(window, cx), window, cx)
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: Size<gpui::Pixels>, window, cx| this.row(area, window, cx)))
    }
}

impl DateFilterContent {
    /// The row, as wide as `area` and in the middle of its height ("center:d:grow").
    fn row(&mut self, area: Size<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (after_picker, before_picker) = self.pickers(window, cx);
        // Both columns grow alike, the first by the odd pixel (`FormLayout.distributedSizes`).
        let both = f32::from(area.width) - Self::size_with(0., window, cx).width;
        let first = (both / 2.).ceil();
        let columns = Self::columns((first, both - first), window, cx);
        after_picker.update(cx, |picker, _| picker.lay_out(columns[2]));
        before_picker.update(cx, |picker, _| picker.lay_out(columns[6]));
        let lefts: Vec<f32> = columns.iter().scan(0., |x, width| Some(std::mem::replace(x, *x + width))).collect();
        let height = jolt_ui::form::field_height(cx);
        let top = ((f32::from(area.height) - height) / 2.).floor().max(0.);
        // The check boxes are centered in the row.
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
            .absolute()
            .top(px(top))
            .w(px(columns.iter().sum()))
            .h(px(height))
            .child(check("date-filter-after", AFTER, self.use_after, true, lefts[0]))
            .child(div().absolute().left(px(lefts[2])).top_0().child(after_picker))
            .child(check("date-filter-before", BEFORE, self.use_before, false, lefts[4]))
            .child(div().absolute().left(px(lefts[6])).top_0().child(before_picker))
            .into_any_element()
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
    let least = DateFilterContent::minimum_size(window, cx);
    let read = content.clone();
    let options = jolt_ui::dialog::DialogOptions {
        buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
        content_min_size: Some(least),
        // `DialogBuilder` with only `addOkAction`.
        ..jolt_ui::dialog::DialogOptions::new("Select Period", content, content_size)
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
