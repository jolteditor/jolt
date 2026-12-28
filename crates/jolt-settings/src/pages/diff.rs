// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/settings/DiffSettingsConfigurable.kt
// - platform/diff-impl/src/com/intellij/diff/impl/DiffSettingsHolder.kt (SharedSettings)
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffSettingsHolder.kt (CONTEXT_RANGE_MODES)

//! Tools | Diff & Merge: how comparisons go from file to file.

use gpui::{
    App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::slider::{self, Slider, SliderEvent};

use crate::form::{Cell, Padding, Row, layout};
use crate::text::message;
use crate::text_diff::{CONTEXT_RANGES, DiffPlace, TextDiffSettings};

pub const ID: &str = "diff.base";

const BUNDLE: &str = "messages.DiffBundle";
/// `TextDiffSettingsHolder.CONTEXT_RANGE_MODE_LABELS`, before the last, which has a text.
const CONTEXT_LINES: [&str; 4] = ["1", "2", "4", "8"];
const HISTORY: [&str; 3] =
    ["settings.diffIncludedInHistory.always", "settings.diffIncludedInHistory.onlyIfOpen", "settings.diffIncludedInHistory.never"];
/// `horizontalDefaultGap`.
const LABEL_GAP: f32 = 16.;

/// `DiffSettingsHolder.DiffSettings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffSettings {
    /// `isGoToNextFileOnNextDifference`: Previous and Next Difference go on to the file beside a comparison's.
    pub go_to_next_file: bool,
}

impl Global for DiffSettings {}

impl Default for DiffSettings {
    fn default() -> Self {
        Self { go_to_next_file: true }
    }
}

impl DiffSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }
}

/// `DiffSettingsConfigurable`.
pub struct DiffPage {
    settings: DiffSettings,
    context_lines: Entity<Slider>,
    history: Entity<ComboBox>,
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl DiffPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let disable = message(BUNDLE, "configurable.diff.collapse.unchanged.ranges.disable", cx);
        let labels = CONTEXT_LINES.map(SharedString::from).into_iter().chain([disable]).collect();
        let context_range = TextDiffSettings::of(DiffPlace::Default, cx).context_range;
        let context_lines = CONTEXT_RANGES.iter().position(|range| *range == context_range).unwrap_or_default();
        let context_lines = cx.new(|cx| Slider::of_choices(labels, context_lines, cx));
        let items = HISTORY.map(|key| message(BUNDLE, key, cx)).to_vec();
        let history = cx.new(|cx| ComboBox::new(items, 1, cx));
        let subscriptions = vec![cx.subscribe(&context_lines, |_, _, _: &SliderEvent, cx| cx.notify())];
        Self { settings: DiffSettings::get(cx), context_lines, history, width: 0., preferred_width: 0., _subscriptions: subscriptions }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    fn context_range(&self, cx: &App) -> Option<usize> {
        CONTEXT_RANGES[self.context_lines.read(cx).value() as usize]
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.settings != DiffSettings::get(cx) || self.context_range(cx) != TextDiffSettings::of(DiffPlace::Default, cx).context_range
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        cx.set_global(self.settings);
        // Comparisons follow it when they compare again.
        let context_range = self.context_range(cx);
        let settings = TextDiffSettings { context_range, ..TextDiffSettings::of(DiffPlace::Default, cx) };
        settings.set(cx);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let (width, preferred_width) = (self.width, self.preferred_width);
        *self = Self { width, preferred_width, ..Self::new(cx) };
        cx.notify();
    }
}

impl Render for DiffPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let group = |key: &str, cx: &mut Context<Self>| Row::group(message(BUNDLE, key, cx));
        let check = |key: &'static str, checked: bool, window: &Window, cx: &mut Context<Self>| {
            let text = message(BUNDLE, key, cx);
            (CheckBox::new(key, text.clone(), checked), CheckBox::width(&text, window, cx), text)
        };
        let unported = |key: &'static str, checked: bool, window: &Window, cx: &mut Context<Self>| {
            let (check, width, text) = check(key, checked, window, cx);
            Row::new(vec![Cell::checkbox(check.unported(), width).searchable(text)]).indent(1)
        };
        let (width, height) = self.context_lines.read(cx).size(window, cx);
        let context = Cell::new(self.context_lines.clone(), width, height, Padding::default(), Some(slider::BASELINE))
            .searchable_items(self.context_lines.read(cx).texts());
        let (next_file, next_file_width, text) =
            check("settings.go.to.the.next.file.after.reaching.last.change", self.settings.go_to_next_file, window, cx);
        let page = cx.weak_entity();
        let next_file = next_file.on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                page.settings.go_to_next_file = checked;
                cx.notify();
            })
            .ok();
        });
        let history = Cell::combo(self.history.clone(), self.history.read(cx).preferred_width(window, cx))
            .searchable_items(super::appearance::items(&self.history, cx))
            .unported();
        let history_label = message(BUNDLE, "settings.diffIncludedInHistory", cx);
        let rows = vec![
            group("settings.diff.name", cx),
            Row::labeled(message(BUNDLE, "settings.context.lines", cx), vec![context]).indent(1),
            Row::new(vec![Cell::checkbox(next_file, next_file_width).searchable(text)]).indent(1),
            Row::new(vec![Cell::label(history_label, window, cx).gap(LABEL_GAP), history]).indent(1),
            group("settings.merge.text", cx),
            unported("settings.automatically.apply.non.conflicting.changes", false, window, cx),
            unported("settings.automatically.resolve.imports.conflicts", false, window, cx),
            unported("settings.highlight.modified.lines.in.gutter", true, window, cx),
        ];
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    const KEYS: &[&str] = &[
        "settings.diff.name",
        "settings.context.lines",
        "settings.go.to.the.next.file.after.reaching.last.change",
        "settings.diffIncludedInHistory",
        "settings.merge.text",
        "settings.automatically.apply.non.conflicting.changes",
        "settings.automatically.resolve.imports.conflicts",
        "settings.highlight.modified.lines.in.gutter",
    ];
    KEYS.iter().copied().chain(HISTORY).map(|key| message(BUNDLE, key, cx)).collect()
}
