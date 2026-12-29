// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/openapi/options/advanced/AdvancedSettings.kt
// - platform/platform-impl/src/com/intellij/openapi/options/advanced/AdvancedSettingsImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CopiedFromEmptySelectionPasteMode.java
// - platform/platform-impl/resources/intellij.platform.ide.impl.xml (advancedSetting)

//! The options of Settings | Advanced Settings: small ones that components all over the app read where they need them.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gpui::App;

thread_local! {
    /// Those that differ from their defaults, by their ids. Only the app's own thread knows them.
    static CHANGED: RefCell<BTreeMap<&'static str, Value>> = const { RefCell::new(BTreeMap::new()) };
}

/// `AdvancedSettingType`, with a value of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Flag(bool),
    Number(i32),
    /// The place among the setting's [`Choice`]s.
    Choice(usize),
}

/// A constant of a setting's `Enum`.
#[derive(Debug)]
pub struct Choice {
    /// What it is saved as.
    pub name: &'static str,
    pub bundle: &'static str,
    pub key: &'static str,
}

/// `AdvancedSettingBean`: its texts are `advanced.setting.ID`, `….description` and `….trailingLabel` in its bundle.
#[derive(Debug)]
pub struct Setting {
    pub id: &'static str,
    pub bundle: &'static str,
    pub default: Value,
    pub choices: &'static [Choice],
}

const APPLICATION: &str = "messages.ApplicationBundle";
const EDITOR: &str = "messages.EditorBundle";
const ANALYSIS: &str = "messages.AnalysisBundle";
const MARKDOWN: &str = "messages.MarkdownBundle";
const MARKDOWN_GROUP: &str = "markdown.settings.name";

impl Setting {
    const fn new(id: &'static str, default: Value) -> Self {
        Self { id, bundle: APPLICATION, default, choices: &[] }
    }

    const fn flag(id: &'static str, default: bool) -> Self {
        Self::new(id, Value::Flag(default))
    }

    const fn number(id: &'static str, default: i32) -> Self {
        Self::new(id, Value::Number(default))
    }

    pub fn value(&self) -> Value {
        CHANGED.with(|changed| changed.borrow().get(self.id).copied()).unwrap_or(self.default)
    }

    /// `AdvancedSettings.getBoolean`.
    pub fn is_on(&self) -> bool {
        self.value() == Value::Flag(true)
    }

    /// `AdvancedSettings.getInt`.
    pub fn count(&self) -> i32 {
        if let Value::Number(number) = self.value() { number } else { 0 }
    }

    /// `AdvancedSettings.getInt`, for how many there may be of something.
    pub fn most(&self) -> usize {
        self.count().max(0) as usize
    }

    /// `AdvancedSettings.getEnum`: the name of the chosen one.
    pub fn choice(&self) -> &'static str {
        if let Value::Choice(index) = self.value() { self.choices.get(index).map_or("", |choice| choice.name) } else { "" }
    }

    /// `AdvancedSettingsImpl.setSetting`. The windows show what follows from it, and [`Changed`] is set.
    pub fn set(&'static self, value: Value, cx: &mut App) {
        if value != self.value() {
            self.put(value);
            cx.set_global(Changed);
            cx.refresh_windows();
        }
    }

    fn put(&'static self, value: Value) {
        CHANGED.with(|changed| {
            let mut changed = changed.borrow_mut();
            if value == self.default {
                changed.remove(self.id)
            } else {
                changed.insert(self.id, value)
            };
        });
    }

    /// The value written as [`Self::saved`] does, if it is one of the setting's.
    fn parse(&self, text: &str) -> Option<Value> {
        match self.default {
            Value::Flag(_) => text.parse().ok().map(Value::Flag),
            Value::Number(_) => text.parse().ok().map(Value::Number),
            Value::Choice(_) => self.choices.iter().position(|choice| choice.name == text).map(Value::Choice),
        }
    }

    fn written(&self, value: Value) -> String {
        match value {
            Value::Flag(on) => on.to_string(),
            Value::Number(number) => number.to_string(),
            Value::Choice(index) => self.choices[index].name.to_owned(),
        }
    }
}

pub static HIDE_SELECTION_TOOLBAR: Setting = Setting::flag("floating.codeToolbar.hide", false);
pub static HIDE_MARKDOWN_TOOLBAR: Setting = Setting { bundle: MARKDOWN, ..Setting::flag("markdown.hide.floating.toolbar", false) };
pub static SKIP_COPY_WITHOUT_SELECTION: Setting = Setting::flag("editor.skip.copy.and.cut.for.empty.selection", false);
pub static SKIP_SELECTING_COPIED_LINE: Setting = Setting::flag("editor.skip.selecting.line.after.copy.empty.selection", false);
/// Where a line that was copied with nothing selected is pasted.
pub static PASTE_COPIED_LINE: Setting = Setting {
    choices: &[
        Choice {
            name: ENTIRE_LINE_ABOVE_CARET,
            bundle: EDITOR,
            key: "combobox.editor.paste.line.copied.from.empty.selection.entire.line.above.caret",
        },
        Choice { name: AT_CARET, bundle: EDITOR, key: "combobox.editor.paste.line.copied.from.empty.selection.at.caret.position" },
        Choice {
            name: TRIM_IF_MIDDLE_LINE,
            bundle: EDITOR,
            key: "combobox.editor.paste.line.copied.from.empty.selection.trim.if.middle.line",
        },
    ],
    ..Setting::new("editor.paste.line.copied.from.empty.selection", Value::Choice(0))
};
pub const ENTIRE_LINE_ABOVE_CARET: &str = "ENTIRE_LINE_ABOVE_CARET";
pub const AT_CARET: &str = "AT_CARET";
pub const TRIM_IF_MIDDLE_LINE: &str = "TRIM_IF_MIDDLE_LINE";
pub static UNDO_LEAVES_CARET: Setting = Setting::flag("editor.undo.transparent.caret.movement", false);
pub static SHOW_SPECIAL_CHARACTERS: Setting = Setting::flag("editor.show.special.chars", true);
/// `TabCharacterPaintMode`: how a tab looks where white space shows.
pub static INLINE_CODE: Setting = Setting {
    choices: &[
        Choice { name: NO_HIGHLIGHTING, bundle: ANALYSIS, key: "documentation.settings.inline.code.highlighting.mode.no.highlighting" },
        Choice { name: "AS_DEFAULT_CODE", bundle: ANALYSIS, key: "documentation.settings.inline.code.highlighting.mode.as.default.code" },
        Choice {
            name: SEMANTIC_HIGHLIGHTING,
            bundle: ANALYSIS,
            key: "documentation.settings.inline.code.highlighting.mode.semantic.highlighting",
        },
    ],
    ..Setting::new("documentation.components.enable.inline.code.highlighting", Value::Choice(1))
};
pub const NO_HIGHLIGHTING: &str = "NO_HIGHLIGHTING";
pub const SEMANTIC_HIGHLIGHTING: &str = "SEMANTIC_HIGHLIGHTING";
pub static HIGHLIGHT_CODE_BLOCKS: Setting = Setting::flag("documentation.components.enable.code.blocks.highlighting", true);
pub static CODE_BACKGROUND: Setting = Setting::flag("documentation.components.enable.code.background", true);
pub static TAB_PAINTING: Setting = Setting {
    choices: &[
        Choice { name: LONG_ARROW, bundle: EDITOR, key: "radio.editor.tab.long.arrow" },
        Choice { name: ARROW, bundle: EDITOR, key: "radio.editor.tab.arrow" },
        Choice { name: "HORIZONTAL_LINE", bundle: EDITOR, key: "radio.editor.tab.horizontal.line" },
    ],
    ..Setting::new("editor.tab.painting", Value::Choice(2))
};
pub const LONG_ARROW: &str = "LONG_ARROW";
pub const ARROW: &str = "ARROW";
/// How wide the room left of the text is in distraction free mode; -1 centers the text.
pub static DISTRACTION_FREE_MARGIN: Setting = Setting::number("editor.distraction.free.margin", -1);
pub static SHOW_ZOOM_INDICATOR: Setting = Setting::flag("editor.show.zoom.indicator", true);
pub static LINE_NUMBER_FONT_SIZE_DELTA: Setting = Setting::number("editor.gutter.linenumber.font.size.delta", -1);
/// Documents with a line of more characters than this are wrapped.
pub static FORCE_SOFT_WRAPS_OVER: Setting = Setting::number("editor.soft.wrap.force.limit", 100_000);
pub static EXTEND_SELECTION_TO_BLANKS: Setting = Setting::flag("editor.selection.expand-whitespaces", true);
pub static CARET_DOWN_AFTER_COMMENT: Setting = Setting::flag("editor.comment.line.caret.down", true);
pub static HIDE_TOOL_WINDOWS_ON_DOUBLE_CLICK: Setting = Setting::flag("editor.maximize.on.double.click", true);
pub static MAXIMIZE_IN_SPLITS_ON_DOUBLE_CLICK: Setting = Setting::flag("editor.maximize.in.splits.on.double.click", false);
/// Whether opening a file shows its tab in another split pane, if it has one there.
pub static OPEN_IN_OTHER_SPLIT: Setting = Setting::flag("editor.open.inactive.splitter", true);
/// Whether an unchanged file's tab, focused as another file opens, makes room for it.
pub static REUSE_UNCHANGED_TABS: Setting = Setting::flag("editor.reuse.not.modified.tabs", false);
/// Whether Enter in a tree that opens a file moves the focus to it.
pub static ENTER_FOCUSES_EDITOR: Setting = Setting::flag("edit.source.on.enter.key.request.focus.in.editor", true);
/// Whether the Project view can have the Scratches and Consoles node.
pub static SHOW_SCRATCHES: Setting = Setting::flag("project.view.show.scratches.and.consoles", true);
/// Whether a project that opens the first time, with no file, shows its README.
pub static OPEN_README: Setting = Setting::flag("ide.open.readme.md.on.startup", true);
pub static EQUAL_SPLITS: Setting = Setting::flag("editor.normalize.splits", false);
pub static KEEP_PINNED_TABS_ON_LEFT: Setting = Setting::flag("editor.keep.pinned.tabs.on.left", true);
pub static USAGES_PAGE_SIZE: Setting = Setting::number("ide.usages.page.size", 100);
pub static MANY_RESULTS: Setting = Setting::number("ide.find.result.count.warning.limit", 1000);
pub static MAX_RECENT_PROJECTS: Setting = Setting::number("ide.max.recent.projects", 50);
pub static MAX_RECENT_FILES: Setting = Setting::number("ide.max.recent.files", 50);
pub static MAX_RECENT_LOCATIONS: Setting = Setting::number("ide.max.recent.locations", 25);
/// The Project view reads it as it is made.
pub static BIGGER_FONT_IN_PROJECT_VIEW: Setting = Setting::flag("bigger.font.in.project.view", false);
pub static COLLAPSE_RECURSIVELY: Setting = Setting::flag("ide.tree.collapse.recursively", true);
pub static ALWAYS_SHOW_HEADER_ICONS: Setting = Setting::flag("ide.always.show.tool.window.header.icons", false);
pub static DRAG_BY_HEADER: Setting = Setting::flag("ide.tool.window.header.dnd", true);
/// Whether the Settings dialog leaves the other windows usable.
pub static NON_MODAL_SETTINGS: Setting = Setting::flag("ide.ui.non.modal.settings.window", true);
pub static SHORTCUTS_IN_WORDS: Setting = Setting::flag("ide.macos.disable.native.shortcut.symbols", false);
pub static MENU_ITEMS_ON_RELEASE: Setting = Setting::flag("ide.trigger.menu.actions.on.rmb.release", true);
pub static CYCLIC_SCROLLING: Setting = Setting::flag("ide.cycle.scrolling", true);
pub static NO_DOUBLE_MODIFIERS: Setting = Setting::flag("ide.suppress.double.click.handler", false);

/// The bundle with a group's name (`groupBundle`).
pub fn group_bundle(group: &str) -> &'static str {
    if group == MARKDOWN_GROUP { MARKDOWN } else { APPLICATION }
}

/// The settings Jolt has, by the keys of their groups' names. The page sorts the groups by their names.
pub static GROUPS: &[(&str, &[&Setting])] = &[
    ("group.advanced.settings.documentation.components", &[&INLINE_CODE, &HIGHLIGHT_CODE_BLOCKS, &CODE_BACKGROUND]),
    (
        "group.advanced.settings.editor",
        &[
            &UNDO_LEAVES_CARET,
            &SKIP_COPY_WITHOUT_SELECTION,
            &SKIP_SELECTING_COPIED_LINE,
            &PASTE_COPIED_LINE,
            &SHOW_SPECIAL_CHARACTERS,
            &SHOW_ZOOM_INDICATOR,
            &TAB_PAINTING,
            &DISTRACTION_FREE_MARGIN,
            &LINE_NUMBER_FONT_SIZE_DELTA,
            &FORCE_SOFT_WRAPS_OVER,
            &EXTEND_SELECTION_TO_BLANKS,
            &CARET_DOWN_AFTER_COMMENT,
            &HIDE_SELECTION_TOOLBAR,
        ],
    ),
    (
        "group.advanced.settings.editor.tabs",
        &[
            &OPEN_IN_OTHER_SPLIT,
            &REUSE_UNCHANGED_TABS,
            &HIDE_TOOL_WINDOWS_ON_DOUBLE_CLICK,
            &MAXIMIZE_IN_SPLITS_ON_DOUBLE_CLICK,
            &EQUAL_SPLITS,
            &KEEP_PINNED_TABS_ON_LEFT,
        ],
    ),
    ("group.advanced.settings.find", &[&USAGES_PAGE_SIZE, &MANY_RESULTS]),
    ("group.advanced.settings.ide", &[&MAX_RECENT_PROJECTS, &MAX_RECENT_FILES, &MAX_RECENT_LOCATIONS]),
    (
        "group.advanced.settings.project.view",
        &[&BIGGER_FONT_IN_PROJECT_VIEW, &ENTER_FOCUSES_EDITOR, &COLLAPSE_RECURSIVELY, &SHOW_SCRATCHES],
    ),
    ("group.advanced.settings.startup", &[&OPEN_README]),
    (MARKDOWN_GROUP, &[&HIDE_MARKDOWN_TOOLBAR]),
    ("group.advanced.settings.tool.windows", &[&ALWAYS_SHOW_HEADER_ICONS, &DRAG_BY_HEADER]),
    (
        "group.advanced.settings.ui",
        &[
            &SHORTCUTS_IN_WORDS,
            // It says "For macOS and Linux only".
            #[cfg(not(target_os = "windows"))]
            &MENU_ITEMS_ON_RELEASE,
            &CYCLIC_SCROLLING,
            &NO_DOUBLE_MODIFIERS,
            &NON_MODAL_SETTINGS,
        ],
    ),
];

/// Set as a setting changes, for what doesn't look at it as it is drawn (`AdvancedSettingsChangeListener`).
pub struct Changed;

impl gpui::Global for Changed {}

/// `getState`: the settings that differ from their defaults, by their ids.
pub fn saved() -> BTreeMap<String, String> {
    let settings = GROUPS.iter().flat_map(|(_, settings)| settings.iter()).copied();
    let changed = settings.filter(|setting| setting.value() != setting.default);
    changed.map(|setting| (setting.id.to_owned(), setting.written(setting.value()))).collect()
}

/// `loadState`.
pub fn load<'a>(saved: impl IntoIterator<Item = (&'a str, &'a str)>) {
    CHANGED.with(|changed| changed.borrow_mut().clear());
    for (id, text) in saved {
        let setting = GROUPS.iter().flat_map(|(_, settings)| settings.iter()).find(|setting| setting.id == id);
        if let Some((setting, value)) = setting.and_then(|setting| Some((setting, setting.parse(text)?))) {
            setting.put(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_differs_from_the_defaults_is_saved() {
        assert!(saved().is_empty());
        CYCLIC_SCROLLING.put(Value::Flag(false));
        LINE_NUMBER_FONT_SIZE_DELTA.put(Value::Number(2));
        PASTE_COPIED_LINE.put(Value::Choice(1));
        SHOW_ZOOM_INDICATOR.put(Value::Flag(true));
        let kept = saved();
        let expected = [
            ("editor.gutter.linenumber.font.size.delta", "2"),
            ("editor.paste.line.copied.from.empty.selection", "AT_CARET"),
            ("ide.cycle.scrolling", "false"),
        ];
        assert_eq!(kept.iter().map(|(id, text)| (id.as_str(), text.as_str())).collect::<Vec<_>>(), expected);

        load([]);
        assert!(CYCLIC_SCROLLING.is_on());
        let strange = [("ide.cycle.scrolling", "perhaps"), ("gone", "true"), ("editor.paste.line.copied.from.empty.selection", "NOWHERE")];
        load(strange);
        assert!(saved().is_empty());
        load(kept.iter().map(|(id, text)| (id.as_str(), text.as_str())));
        assert_eq!((CYCLIC_SCROLLING.is_on(), LINE_NUMBER_FONT_SIZE_DELTA.count(), PASTE_COPIED_LINE.choice()), (false, 2, AT_CARET));
    }
}
