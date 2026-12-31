// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-log/impl/src/com/intellij/vcs/log/ui/VcsLogConfigurable.kt.

//! Version Control | Log: what Git's log and the histories of files show.

use std::ops::RangeInclusive;

use gpui::{App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form::field_width;
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::editor_general::{TINY, field};
use crate::form::{Cell, Row, layout};
use crate::log_options::{issue_preview_delay, set_issue_preview_delay};
use crate::log_properties::{HISTORY_DETAILS, HISTORY_DIFF_PREVIEW, HISTORY_PREVIEW_AT_THE_BOTTOM, LogProperty, SHOW_FILE_NAMES};
use crate::text::{message, text};
use crate::{LogColumn, LogOption, LogProperties};

pub const ID: &str = "vcs.log";

const LOG: &str = "messages.VcsLogBundle";

/// The options of the log before those of its comparison, with the actions that say what they are.
const VIEW_OPTIONS: [(LogOption, &str); 6] = [
    (LogOption::CompactReferences, "action.Vcs.Log.CompactReferencesView.description"),
    (LogOption::TagNames, "action.Vcs.Log.ShowTagNames.description"),
    (LogOption::CommitDate, "action.Vcs.Log.PreferCommitDate.description"),
    (LogOption::ReferencesOnTheLeft, "action.Vcs.Log.AlignLabels.description"),
    (LogOption::ChangesToParents, "action.Vcs.Log.ShowChangesFromParents.description"),
    (LogOption::IssuePreview, "action.Vcs.Log.ShowIssuePreviewOnHover.description"),
];

const HISTORY_OPTIONS: [(LogProperty, &str); 2] =
    [(HISTORY_DETAILS, "action.Vcs.Log.ShowDetailsAction.description"), (SHOW_FILE_NAMES, "vcs.log.settings.show.file.names")];

/// The log and the histories, on the page one after the other.
const LOG_PART: usize = 0;
const HISTORIES_PART: usize = 1;

/// A box or a pair of radio buttons of a part.
#[derive(Clone, Copy)]
enum Toggle {
    /// By its place among the part's options.
    Option(usize),
    Preview,
    PreviewAtTheBottom,
    /// By its place in `LogColumn::OPTIONAL`.
    Column(usize),
}

/// What is on in a part.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    options: Vec<bool>,
    preview: bool,
    preview_at_the_bottom: bool,
    columns: Vec<bool>,
}

impl Part {
    fn place(&mut self, toggle: Toggle) -> &mut bool {
        match toggle {
            Toggle::Option(index) => &mut self.options[index],
            Toggle::Preview => &mut self.preview,
            Toggle::PreviewAtTheBottom => &mut self.preview_at_the_bottom,
            Toggle::Column(index) => &mut self.columns[index],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Values {
    parts: [Part; 2],
    issue_preview_delay: u32,
}

/// The properties of the log and of the histories.
fn properties(root: Option<&MachinePath>) -> [LogProperties; 2] {
    let root = root.unwrap_or(MachinePath::new(""));
    [LogProperties::of_log(root), LogProperties::of_histories(root)]
}

impl Values {
    fn read(root: Option<&MachinePath>, cx: &App) -> Self {
        let [log, histories] = properties(root);
        let columns = |properties: &LogProperties| LogColumn::OPTIONAL.map(|column| properties.is_visible(column)).into();
        let log = Part {
            options: VIEW_OPTIONS.map(|(option, _)| option.is_on(cx)).into(),
            preview: LogOption::DiffPreview.is_on(cx),
            preview_at_the_bottom: LogOption::PreviewAtTheBottom.is_on(cx),
            columns: columns(&log),
        };
        let histories = Part {
            options: HISTORY_OPTIONS.map(|(property, _)| histories.is_on(property)).into(),
            preview: histories.is_on(HISTORY_DIFF_PREVIEW),
            preview_at_the_bottom: histories.is_on(HISTORY_PREVIEW_AT_THE_BOTTOM),
            columns: columns(&histories),
        };
        Self { parts: [log, histories], issue_preview_delay: issue_preview_delay() }
    }

    fn write(&self, saved: &Self, root: Option<&MachinePath>, cx: &mut App) {
        let [log, histories] = &self.parts;
        for ((option, _), on) in VIEW_OPTIONS.into_iter().zip(&log.options) {
            option.set(*on, cx);
        }
        LogOption::DiffPreview.set(log.preview, cx);
        LogOption::PreviewAtTheBottom.set(log.preview_at_the_bottom, cx);
        if self.issue_preview_delay != saved.issue_preview_delay {
            set_issue_preview_delay(self.issue_preview_delay);
        }
        let properties = properties(root);
        for (part, properties) in properties.iter().enumerate() {
            let (now, before) = (&self.parts[part].columns, &saved.parts[part].columns);
            for (index, column) in LogColumn::OPTIONAL.into_iter().enumerate().filter(|(index, _)| now[*index] != before[*index]) {
                properties.show_column(column, now[index]);
            }
        }
        let [_, of_histories] = properties;
        for ((property, _), on) in HISTORY_OPTIONS.into_iter().zip(&histories.options) {
            of_histories.turn(property, *on);
        }
        of_histories.turn(HISTORY_DIFF_PREVIEW, histories.preview);
        of_histories.turn(HISTORY_PREVIEW_AT_THE_BOTTOM, histories.preview_at_the_bottom);
        LogProperties::tell_changed(cx);
    }
}

/// `VcsLogConfigurable`.
pub struct LogPage {
    root: Option<MachinePathBuf>,
    shown: Values,
    saved: Values,
    issue_preview_delay: Entity<TextField>,
    width: f32,
    preferred_width: f32,
    _subscription: Subscription,
}

/// The issue preview's delays, and what an arrow key changes one by (`booleanPropertyCheckboxWithMsDelayValueRow`).
const DELAYS: RangeInclusive<i32> = 0..=2500;
const DELAY_STEP: i32 = 250;

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut keys = vec![
        "group.Vcs.Log.PresentationSettings.text",
        "action.Vcs.Log.ShowDiffPreview.description",
        "vcs.log.settings.diff.preview.location",
        "action.Vcs.Log.MoveDiffPreviewToBottom.text",
        "action.Vcs.Log.MoveDiffPreviewToRight.text",
        "vcs.log.settings.visible.columns",
        "vcs.log.settings.group.indexing.title",
        "vcs.log.settings.enable.index.checkbox.comment",
        "vcs.log.settings.group.file.history.title",
    ];
    keys.extend(VIEW_OPTIONS.map(|(_, key)| key));
    keys.extend(HISTORY_OPTIONS.map(|(_, key)| key));
    let mut hits: Vec<SharedString> = keys.into_iter().map(|key| message(LOG, key, cx)).collect();
    hits.push(indexing_text(cx));
    hits.extend(LogColumn::OPTIONAL.map(|column| {
        let (bundle, key) = column.name();
        message(bundle, key, cx)
    }));
    hits
}

/// The project's version controls can all be indexed (`getVcsNames`).
fn indexing_text(cx: &App) -> SharedString {
    text(LOG, "vcs.log.settings.enable.index.checkbox", &["0", ""], cx)
}

impl LogPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let root = cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone());
        let saved = Values::read(root.as_deref(), cx);
        let delay = field(&saved.issue_preview_delay.to_string(), cx);
        let subscription = cx.subscribe(&delay, |page, field, _: &TextFieldEvent, cx| {
            if let Some(delay) = int_text_field::value(&field, Some(&DELAYS), cx) {
                page.shown.issue_preview_delay = delay.unsigned_abs();
            }
            cx.notify();
        });
        Self { root, shown: saved.clone(), saved, issue_preview_delay: delay, width: 0., preferred_width: 0., _subscription: subscription }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.shown != self.saved || int_text_field::is_changed(&self.issue_preview_delay, self.saved.issue_preview_delay, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        if self.is_modified(cx) {
            self.shown.write(&self.saved, self.root.as_deref(), cx);
        }
        self.saved = self.shown.clone();
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    /// The check box of `toggle` in a part of the page, or its radio button for `turns_to` one way or the other.
    fn toggle(
        &self,
        part: usize,
        toggle: Toggle,
        text: SharedString,
        turns_to: Option<(bool, &RadioGroup)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let (turns_to, group) = turns_to.unzip();
        let (id, number) = match toggle {
            Toggle::Option(index) => ("log-option", index),
            Toggle::Preview => ("log-preview", 0),
            Toggle::PreviewAtTheBottom => ("log-preview-place", usize::from(turns_to == Some(true))),
            Toggle::Column(index) => ("log-column", index),
        };
        let id = gpui::ElementId::from((id, 10 * part + number));
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let mut shown = self.shown.parts[part].clone();
        let on = *shown.place(toggle);
        let button = match group {
            Some(group) => CheckBox::radio(id, text.clone(), turns_to == Some(on)).in_group(group).enabled(shown.preview),
            None => CheckBox::new(id, text.clone(), on),
        };
        let button = button.on_toggle(move |on, _, cx| {
            let change = |page: &mut Self, cx: &mut Context<Self>| {
                *page.shown.parts[part].place(toggle) = turns_to.unwrap_or(on);
                cx.notify();
            };
            page.update(cx, change).ok();
        });
        Cell::checkbox(button, width).searchable(text)
    }

    /// The rows of a part's comparison and of its columns (`diffPreviewLocationGroup`, `columnVisibilityGroup`).
    fn preview_and_columns(&self, part: usize, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let shows = message(LOG, "action.Vcs.Log.ShowDiffPreview.description", cx);
        let (bottom, right) = (
            message(LOG, "action.Vcs.Log.MoveDiffPreviewToBottom.text", cx),
            message(LOG, "action.Vcs.Log.MoveDiffPreviewToRight.text", cx),
        );
        let group = RadioGroup::default();
        let places = [(bottom, true), (right, false)]
            .map(|(text, at_the_bottom)| self.toggle(part, Toggle::PreviewAtTheBottom, text, Some((at_the_bottom, &group)), window, cx));
        let location = message(LOG, "vcs.log.settings.diff.preview.location", cx);
        let mut rows = vec![
            Row::new(vec![self.toggle(part, Toggle::Preview, shows, None, window, cx)]).indent(1),
            Row::labeled(location, places.into()).label_enabled(self.shown.parts[part].preview).indent(2),
            Row::group(message(LOG, "vcs.log.settings.visible.columns", cx)).indent(1),
        ];
        for (index, column) in LogColumn::OPTIONAL.into_iter().enumerate() {
            let (bundle, name) = column.name();
            let name = message(bundle, name, cx);
            rows.push(Row::new(vec![self.toggle(part, Toggle::Column(index), name, None, window, cx)]).indent(2));
        }
        rows
    }
}

impl Render for LogPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = vec![Row::group(message(LOG, "group.Vcs.Log.PresentationSettings.text", cx)).top_gap(0.)];
        for (index, (option, text)) in VIEW_OPTIONS.into_iter().enumerate() {
            let text = message(LOG, text, cx);
            let mut row = Row::new(vec![self.toggle(LOG_PART, Toggle::Option(index), text, None, window, cx)]);
            if option == LogOption::IssuePreview {
                let width = field_width(TINY, window, cx);
                let delay = IntTextField::new(self.issue_preview_delay.clone(), width).range(DELAYS).keyboard_step(DELAY_STEP);
                let delay = Cell::field(delay, width);
                let unit = Cell::label(message("messages.ApplicationBundle", "editbox.ms", cx), window, cx);
                row.cells.extend([delay, unit]);
                row.cells = row.cells.into_iter().map(Cell::unported).collect();
            }
            rows.push(row.indent(1));
        }
        rows.extend(self.preview_and_columns(LOG_PART, window, cx));
        let indexing = indexing_text(cx);
        let width = CheckBox::width(&indexing, window, cx);
        rows.extend([
            Row::group(message(LOG, "vcs.log.settings.group.indexing.title", cx)),
            // Jolt has no index of the log.
            Row::new(vec![Cell::checkbox(CheckBox::new("log-indexing", indexing, true).unported(), width)]).indent(1),
            Row::comment(message(LOG, "vcs.log.settings.enable.index.checkbox.comment", cx), true).indent(1),
            Row::group(message(LOG, "vcs.log.settings.group.file.history.title", cx)),
        ]);
        for (index, (_, text)) in HISTORY_OPTIONS.into_iter().enumerate() {
            let text = message(LOG, text, cx);
            rows.push(Row::new(vec![self.toggle(HISTORIES_PART, Toggle::Option(index), text, None, window, cx)]).indent(1));
        }
        rows.extend(self.preview_and_columns(HISTORIES_PART, window, cx));
        let (page, preferred_width, _) = layout(rows, Some(self.width), window, cx);
        self.preferred_width = preferred_width;
        page
    }
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    use super::*;

    #[gpui::test]
    fn keeps_what_is_applied(cx: &mut gpui::TestAppContext) {
        let root = MachinePath::new("/nowhere/log-page");
        crate::ProjectProperties::keep_in_memory(root);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(crate::ProjectRoot(Some(root.to_path_buf())));
        });
        let page = cx.new(LogPage::new);
        page.update(cx, |page, cx| {
            let histories = &mut page.shown.parts[HISTORIES_PART];
            assert_eq!(histories.columns, [true, false, true, false]);
            assert!(histories.preview && !histories.preview_at_the_bottom);
            for toggle in [Toggle::Option(1), Toggle::PreviewAtTheBottom, Toggle::Column(1), Toggle::Column(0)] {
                let place = histories.place(toggle);
                *place = !*place;
            }
            assert!(page.is_modified(cx));
            page.shown.parts[LOG_PART].preview = true;
            // The log's columns and the delay, which all projects share, would go to the settings of whoever runs the tests.
            page.apply(cx);
            assert!(!page.is_modified(cx));
            let applied = page.shown.clone();
            page.reset(cx);
            assert_eq!(page.shown, applied);
            assert!(LogOption::DiffPreview.is_on(cx));

            // A number out of range is a change, which applying leaves out.
            page.issue_preview_delay.update(cx, |field, cx| field.set_text("2501", cx));
            assert!(page.is_modified(cx));
            page.apply(cx);
            assert_eq!(page.shown, applied);
        });
        let histories = LogProperties::of_histories(root);
        assert!(histories.is_on(SHOW_FILE_NAMES) && histories.is_on(HISTORY_PREVIEW_AT_THE_BOTTOM) && !histories.is_on(HISTORY_DETAILS));
        assert_eq!(histories.columns(), [LogColumn::Date, LogColumn::Commit, LogColumn::Hash]);
    }
}
