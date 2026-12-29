// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/actions/ShowUsagesAction.java
// - platform/lang-impl/src/com/intellij/find/actions/ShowUsagesHeader.kt
// - platform/lang-impl/src/com/intellij/find/actions/ShowUsagesTable.java
// - platform/lang-impl/src/com/intellij/find/actions/ShowUsagesTableCellRenderer.java
// - platform/usageView/src/com/intellij/usages/ShowUsagesSettings.kt
// - platform/lang-impl/src/com/intellij/ide/util/scopeChooser/ScopeChooserGroup.kt

//! The Show Usages popup: the usages of the name at the caret, listed over the editor.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Render, SharedString, Size, Styled as _, Task, WeakEntity, Window, div, px, size,
};
use jolt_editor::Editor;
use jolt_settings::{AppProperties, ProjectProperties};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::advanced_settings::USAGES_PAGE_SIZE;
use jolt_ui::balloon::Position;
use jolt_ui::colored_text::{ColoredCell, Fragment, ICON_SIZE};
use jolt_ui::editor_hint::{EditorHint, HintLink};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::name_matcher::MinusculeMatcher;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu};
use jolt_ui::popup_window::GivenSize;
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::table::{CellState, Table, TableColumn, TableEvent, TableLook};
use jolt_ui::text_metrics::{java_string_width, java_text_width};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActionButton, ActionButtonWithText, ActiveTheme as _, FontMetrics};
use serde::{Deserialize, Serialize};

use super::filters::{self, FILTERS, Filters};
use super::model::Usage;
use super::{LanguageUsages, UsageSearch, snippet};
use crate::editor_area::{EditorArea, EditorAreaEvent};
use crate::find_files::{ALL_PLACES, PROJECT_FILES, SearchSource, usages_at};
use crate::search_everywhere::{info_height, info_row};
use crate::usage_preview::{Previewed, UsagePreview};

/// How long the search may take before the popup shows without its results.
const SHOW_DELAY: Duration = Duration::from_millis(300);
/// The preview follows the selection after this (`previewUpdater`).
const PREVIEW_DELAY: Duration = Duration::from_millis(50);
/// `ShowUsagesTable.MAX_COLUMN_WIDTH` and `MIN_COLUMN_WIDTH`.
const MAX_COLUMN_WIDTH: f32 = 500.;
const MIN_COLUMN_WIDTH: f32 = 200.;
/// `getPreferredBounds`: the most rows shown, and with the preview.
const MAX_ROWS: usize = 30;
const MAX_ROWS_WITH_PREVIEW: usize = 20;
/// `getPreferredBounds`: the room under the rows when all of them show.
const ROOM_UNDER_ROWS: f32 = 4.;
/// The lines the preview shows at least (`getLineHeight() * 5`).
const PREVIEW_LINES: f32 = 5.;
/// `ShowUsagesHeader`'s gaps: `RightGap.SMALL`, after the title, after the status, and the pin
/// button's shift.
const SMALL_GAP: f32 = 6.;
const TITLE_GAP: f32 = 12.;
const STATUS_GAP: f32 = 8.;
/// `createComplexPopupToolbarBorder`'s inset under the line.
const TOOLBAR_MARGIN: f32 = 4.;
/// The filler before the options and the settings toolbar's left border.
const TOOLBAR_GAP: f32 = 8.;
/// `ActionPlaces.SHOW_USAGES_POPUP_TOOLBAR`.
const TOOLBAR: Option<&str> = Some("ShowUsagesPopupToolbar");
/// The padding fragment of a usage without an icon, which only widens its column.
const TEXT_PADDING: f32 = 21.;
/// `RoundedColoredComponent`'s `ARC`, `LEFT_OFFSET` and `rectInsets`.
const TAG_ARC: f32 = 8.;
const TAG_OFFSET: f32 = 6.;
const TAG_INSETS: (f32, f32) = (6., 1.);
/// The popup's own actions, whose ids Jolt gives.
const MERGE_SAME_LINE: &str = "MergeSameLineUsages";
const PREVIEW_SOURCE: &str = "UsageView.PreviewSource";
const SHORT_FILE_PATH: &str = "UsageGrouping.ShortFilePath";
/// `FindUsagesSettings.defaultScopeName`.
pub(super) const SCOPE_KEY: &str = "FindUsagesSettings.defaultScopeName";

/// `ShowUsagesSettings`: the popup's own, kept apart from the Find tool window's.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    filter_duplicated_line: bool,
    show_short_file_path: bool,
    preview_source: bool,
}

const SETTINGS_KEY: &str = "ShowUsagesSettings";

impl Default for Settings {
    fn default() -> Self {
        Self { filter_duplicated_line: true, show_short_file_path: true, preview_source: false }
    }
}

impl Settings {
    fn load() -> Self {
        AppProperties::get(SETTINGS_KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
    }

    fn save(&self) {
        AppProperties::set(SETTINGS_KEY, serde_json::to_value(self).unwrap_or_default());
    }
}

/// The scope usages are looked for in by default (`FindUsagesSettings.getDefaultScopeName`).
pub(crate) fn default_scope(source: &SearchSource) -> usize {
    let name = ProjectProperties::get(source.root(), SCOPE_KEY);
    let name = name.as_ref().and_then(|name| name.as_str());
    let found = name.and_then(|name| source.all_scopes().find(|(_, scope, _)| *scope == name)).map(|(index, ..)| index);
    found.unwrap_or(PROJECT_FILES)
}

/// A row of the popup's table.
#[derive(Clone)]
enum Row {
    /// Usages of one line, or a single one; whether the caret is in it (`originUsageCheck`).
    Usage(Vec<Usage>, bool),
    /// A text across the row: its normal and bold parts.
    Text(TextRow, Vec<(String, bool)>),
}

#[derive(Clone, Copy, PartialEq)]
enum TextRow {
    Searching,
    /// `MORE_USAGES_SEPARATOR`.
    More,
    /// `USAGES_OUTSIDE_SCOPE_SEPARATOR`.
    Outside,
}

impl Row {
    fn usage(&self) -> Option<&Usage> {
        match self {
            Self::Usage(usages, _) => usages.first(),
            Self::Text(..) => None,
        }
    }

    fn snippet(usages: &[Usage]) -> &[snippet::Chunk] {
        let Some(first) = usages.first() else { return &[] };
        first.merged_snippet.as_ref().filter(|_| usages.len() > 1).unwrap_or(&first.snippet)
    }

    fn file_name(usage: &Usage, short_path: bool) -> String {
        if short_path { usage.name.to_string() } else { usage.path.file_name().unwrap_or_default().to_string_lossy().into_owned() }
    }
}

/// The rows of `usages`, those of one line together if `merge`.
fn usage_rows(usages: &[Usage], merge: bool, caret: Option<(&Path, usize)>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for usage in usages {
        let current =
            caret.is_some_and(|(path, offset)| usage.path.as_path() == path && usage.range.start <= offset && offset <= usage.range.end);
        match rows.last_mut() {
            Some(Row::Usage(line, has_caret)) if merge && line[0].path == usage.path && line[0].line == usage.line => {
                line.push(usage.clone());
                *has_caret |= current;
            }
            _ => rows.push(Row::Usage(vec![usage.clone()], current)),
        }
    }
    rows
}

pub(crate) struct ShowUsages {
    usages: LanguageUsages,
    source: SearchSource,
    scope: usize,
    /// Where the caret was.
    caret: (PathBuf, usize),
    area: WeakEntity<EditorArea>,
    editor: Entity<Editor>,
    /// The project's window, which the popup is over.
    frame: gpui::AnyWindowHandle,
    window: Option<gpui::AnyWindowHandle>,
    settings: Settings,
    filters: Filters,
    /// The usages found so far, no more than `limit`; whether there are more, and how many places
    /// the scope leaves out.
    found: Vec<Usage>,
    limit: usize,
    more: bool,
    outside: usize,
    searching: bool,
    search: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    /// Told once the search has ended.
    ended: Option<futures::channel::oneshot::Sender<()>>,
    rows: Rc<RefCell<Vec<Row>>>,
    short_path: Rc<Cell<bool>>,
    table: Entity<Table>,
    preview: Entity<UsagePreview>,
    preview_update: Option<Task<()>>,
    /// The preview's height, which stays as the popup is resized (`KEEP_SECOND_SIZE`).
    preview_height: Option<f32>,
    progress_icon: Entity<jolt_ui::spinning_icon::SpinningIcon>,
    popup: ContextMenu,
    scope_bounds: Rc<Cell<Bounds<Pixels>>>,
    mouse: Entity<WindowMouse>,
    /// The widest it has been, and the rows changed since it was sized.
    minimum_width: f32,
    outdated: bool,
    /// The size given last, and whether the user has given another (`manuallyResized`).
    given: Option<GivenSize>,
    resized: bool,
    closed: bool,
    _keys: gpui::Subscription,
}

impl Focusable for ShowUsages {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

fn message(key: &str, args: &[&str], cx: &App) -> String {
    ActionTexts::message("messages.UsageViewBundle", key, args, cx).unwrap_or_default().to_string()
}

fn find_message(key: &str, args: &[&str], cx: &App) -> String {
    ActionTexts::message("messages.FindBundle", key, args, cx).unwrap_or_default().to_string()
}

impl ShowUsages {
    fn new(
        usages: LanguageUsages,
        source: SearchSource,
        scope: usize,
        area: WeakEntity<EditorArea>,
        editor: Entity<Editor>,
        frame: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
        let settings = Settings::load();
        let short_path = Rc::new(Cell::new(settings.show_short_file_path));
        let table = cx.new(|cx| usages_table(rows.clone(), short_path.clone(), !settings.preview_source, cx));
        let this = cx.weak_entity();
        // The shortcuts registered on the popup come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        Self {
            caret: (usages.path.clone(), usages.offset),
            usages,
            source,
            scope,
            preview: cx.new(|_| UsagePreview::viewer(area.clone())),
            area,
            editor,
            frame,
            window: None,
            settings,
            filters: Filters::load(),
            found: Vec::new(),
            limit: USAGES_PAGE_SIZE.most(),
            more: false,
            outside: 0,
            searching: false,
            search: None,
            cancel: Arc::default(),
            ended: None,
            rows,
            short_path,
            table,
            preview_update: None,
            preview_height: None,
            progress_icon: cx.new(|_| Default::default()),
            popup: ContextMenu::default(),
            scope_bounds: Rc::default(),
            mouse: cx.new(|_| WindowMouse::default()),
            minimum_width: 0.,
            outdated: true,
            given: None,
            resized: false,
            closed: false,
            _keys: keys,
        }
    }

    /// The search for the usages in the scope.
    fn scoped(&self) -> LanguageUsages {
        self.usages.clone().in_scope(self.source.usage_scope(self.scope))
    }

    /// Looks for the usages, again if it has before (`showElementUsages`).
    fn search(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        (self.found, self.more, self.outside) = (Vec::new(), false, 0);
        self.searching = true;
        self.minimum_width = 0.;
        self.rebuild(cx);
        let usages = self.scoped();
        let (places, scope, limit) = (usages.ask(cx), usages.scope, self.limit);
        let (cancel, buffers, root) = (self.cancel.clone(), self.source.buffers(), self.source.root().to_owned());
        self.search = Some(cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move {
                let (mut found, mut more) = (Vec::new(), false);
                let outside = usages_at(places.await, &root, &scope, &buffers, &cancel, |usages| {
                    found.extend(usages);
                    if found.len() > limit {
                        found.truncate(limit);
                        more = true;
                        cancel.store(true, Ordering::Relaxed);
                    }
                });
                (found, more, outside)
            });
            let (found, more, outside) = found.await;
            this.update(cx, |this, cx| {
                (this.found, this.more, this.outside) = (found, more, outside);
                this.searching = false;
                this.rebuild(cx);
                if let Some(ended) = this.ended.take() {
                    _ = ended.send(());
                }
                if this.window.is_some() {
                    this.settle(cx);
                }
            })
            .ok();
        }));
    }

    /// Makes the rows (`rebuildTable`): the usages, then what else there is to say about them.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let selected = {
            let row = self.table.read(cx).selected();
            let rows = self.rows.borrow();
            row.and_then(|row| rows.get(row)).and_then(Row::usage).map(|usage| (usage.path.clone(), usage.range.clone()))
        };
        let caret = (self.caret.0.as_path(), self.caret.1);
        let mut rows = usage_rows(&self.found, self.settings.filter_duplicated_line, Some(caret));
        let count = rows.len();
        if self.more {
            let text = find_message("show.usages.more.usages.label", &[], cx);
            rows.push(Row::Text(TextRow::More, vec![("...<".into(), false), (text, true), (">...".into(), false)]));
        } else if self.outside > 0 {
            let text = self.outside_text(cx);
            rows.push(Row::Text(TextRow::Outside, vec![("...<".into(), false), (text, true), (">...".into(), false)]));
        }
        if rows.is_empty() && self.searching {
            let text = ActionTexts::message("messages.UsageViewBundle", "progress.searching", &[], cx);
            rows.push(Row::Text(TextRow::Searching, vec![(text.map_or("Searching…".into(), |text| text.to_string()), true)]));
        }
        // The same usage stays selected, else the first, or the one after it when that is where the
        // caret is.
        let same = selected.and_then(|(path, range)| {
            rows.iter().position(|row| row.usage().is_some_and(|usage| usage.path == path && usage.range == range))
        });
        let first = usize::from(count > 1 && matches!(rows[0], Row::Usage(_, true)));
        let length = rows.len();
        *self.rows.borrow_mut() = rows;
        self.outdated = true;
        self.table.update(cx, |table, cx| {
            table.set_row_count(length, cx);
            table.select((length > 0).then_some(same.unwrap_or(first)), cx);
        });
        self.update_preview(cx);
        cx.notify();
    }

    fn outside_text(&self, cx: &App) -> String {
        message("0.usages.are.out.of.scope", &[&self.outside.to_string(), self.source.scope_name(self.scope)], cx)
    }

    /// Whether the popup isn't needed once the search has ended: nothing was found, or one place to
    /// go to right away.
    fn settle(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closed {
            return true;
        }
        let scope = self.source.scope_name(self.scope).to_owned();
        let rows = self.rows.borrow();
        if self.found.is_empty() {
            let warning = self.outside > 0;
            let text = if warning { self.outside_text(cx) } else { message("no.usages.found.in", &[&scope], cx) };
            drop(rows);
            let editor = self.editor.clone();
            let hint = self.hint(text, &editor, cx);
            let hint = if warning { hint.warning() } else { hint };
            self.leave(cx, move |_, _, cx| editor.update(cx, |editor, cx| editor.caret_hint(hint, cx)));
            return true;
        }
        let [Row::Usage(usages, _)] = &rows[..] else { return false };
        let text = match usages.len() {
            1 => message("show.usages.only.usage", &[&scope], cx),
            count => message("all.usages.are.in.this.line", &[&count.to_string(), &scope], cx),
        };
        let (path, offset) = (usages[0].path.to_path_buf(), usages[0].range.start);
        drop(rows);
        let again = self.restart();
        let paragraph = self.again_text(cx);
        self.leave(cx, move |area, window, cx| {
            area.navigate_to(path.clone(), offset, true, window, cx);
            if let Some(editor) = area.cached_editor(&path) {
                let hint = usages_hint(text, paragraph, again, &editor, cx);
                editor.update(cx, |editor, cx| editor.caret_hint(hint, cx));
            }
        });
        true
    }

    /// `cancelAndShowHint`'s hint over `editor`.
    fn hint(&self, text: String, editor: &Entity<Editor>, cx: &App) -> EditorHint {
        usages_hint(text, self.again_text(cx), self.restart(), editor, cx)
    }

    /// The search to run again with other options.
    fn restart(&self) -> Restart {
        Restart { usages: self.usages.clone(), scope: self.scope, area: self.area.clone() }
    }

    /// The gear and its shortcut (`SettingsAction`): the options, and then the popup with them.
    fn ask_options(&mut self, cx: &mut Context<Self>) {
        let (restart, editor) = (self.restart(), self.editor.clone());
        self.leave(cx, move |area, window, cx| {
            let source = area.search_everywhere(cx).0;
            restart.ask(source, editor, window, cx);
        });
    }

    /// `getSecondInvocationHint`: where the action looks when it is invoked again.
    fn again_text(&self, cx: &App) -> Option<String> {
        let shortcut = ActionShortcuts::text("ShowUsages", cx).filter(|_| self.scope != ALL_PLACES)?;
        Some(find_message("show.usages.advertisement", &[&shortcut, self.source.scope_name(ALL_PLACES)], cx))
    }

    /// Closes the popup and goes on in the project's window.
    fn leave(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut EditorArea, &mut Window, &mut Context<EditorArea>) + 'static) {
        self.close(cx);
        let (frame, area) = (self.frame, self.area.clone());
        cx.defer(move |cx| {
            frame.update(cx, |_, window, cx| area.update(cx, |area, cx| then(area, window, cx)).ok()).ok();
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.search = None;
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        }
    }

    /// `itemChoseCallback`.
    fn choose(&mut self, row: usize, cx: &mut Context<Self>) {
        let row = self.rows.borrow().get(row).cloned();
        match row {
            Some(Row::Usage(usages, _)) => {
                let (path, offset) = (usages[0].path.to_path_buf(), usages[0].range.start);
                self.leave(cx, move |area, window, cx| area.navigate_to(path, offset, true, window, cx));
            }
            Some(Row::Text(TextRow::More, _)) => {
                self.limit += USAGES_PAGE_SIZE.most();
                self.search(cx);
            }
            // `showUsagesInMaximalScope`.
            Some(Row::Text(TextRow::Outside, _)) => self.set_scope(ALL_PLACES, cx),
            Some(Row::Text(TextRow::Searching, _)) | None => {}
        }
    }

    fn set_scope(&mut self, scope: usize, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.limit = USAGES_PAGE_SIZE.most();
            self.search(cx);
        }
    }

    /// The pin button and the shortcut of Find Usages (`OpenInToolWindow`): the usages in the Find
    /// tool window.
    fn pin(&mut self, cx: &mut Context<Self>) {
        let search = UsageSearch::Language(self.scoped());
        self.leave(cx, move |_, _, cx| cx.emit(EditorAreaEvent::ShowUsages(search)));
    }

    /// The popup's shortcuts. Returns whether `stroke` is one.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.popup.is_open() {
            return false;
        }
        let in_table = self.table.focus_handle(cx).is_focused(window);
        let searches = self.table.update(cx, |table, _| table.speed_search().is_active());
        let modifiers = stroke.modifiers;
        let plain = !modifiers.modified();
        let matches = |id: &str, cx: &App| ActionKeystrokes::matches(id, stroke, cx);
        match stroke.key.as_str() {
            "escape" if plain && !searches => self.close(cx),
            "enter" if plain && in_table => {
                if let Some(row) = self.table.read(cx).selected() {
                    self.choose(row, cx);
                }
            }
            "home" | "end" | "pageup" | "pagedown" if plain && in_table => {
                let action = match stroke.key.as_str() {
                    "home" => "selectFirstRow",
                    "end" => "selectLastRow",
                    "pageup" => "scrollUp",
                    _ => "scrollDown",
                };
                self.table.update(cx, |table, cx| table.perform_action(action, cx));
            }
            "l" if modifiers.control && modifiers.number_of_modifiers() == 1 && in_table => self.toggle(MERGE_SAME_LINE, cx),
            _ if matches("ShowSettingsAndFindUsages", cx) => self.ask_options(cx),
            _ if matches("FindUsages", cx) => self.pin(cx),
            _ if matches("ShowUsages", cx) => self.set_scope(ALL_PLACES, cx),
            _ => match FILTERS.into_iter().find(|id| matches(id, cx)) {
                Some(id) => self.toggle(id, cx),
                None => return false,
            },
        }
        true
    }

    /// Toggles one of the toolbar's settings.
    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            MERGE_SAME_LINE => self.settings.filter_duplicated_line ^= true,
            SHORT_FILE_PATH => self.settings.show_short_file_path ^= true,
            PREVIEW_SOURCE => {
                self.settings.preview_source ^= true;
                // The popup shows anew, sized for what it shows.
                (self.resized, self.preview_height) = (false, None);
                let hover = !self.settings.preview_source;
                self.table.update(cx, |table, cx| table.set_look(look(hover, cx)));
            }
            id => self.filters.toggle(id),
        }
        self.settings.save();
        self.short_path.set(self.settings.show_short_file_path);
        self.minimum_width = 0.;
        self.rebuild(cx);
    }

    /// Shows the selected usages in the preview soon.
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        if !self.settings.preview_source {
            return;
        }
        self.preview_update = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            this.update(cx, |this, cx| {
                let row = this.table.read(cx).selected().and_then(|row| this.rows.borrow().get(row).cloned());
                let usages = match row {
                    Some(Row::Usage(usages, _)) => usages,
                    _ => Vec::new(),
                };
                let shown = Previewed::new(usages.into_iter().map(|usage| (usage.path, (usage.range.start, usage.range.end))));
                let buffers = this.source.buffers();
                this.preview.update(cx, |preview, cx| preview.show(shown, buffers, cx));
            })
            .ok();
        }));
    }

    /// `setStatusText`.
    fn status(&self, cx: &App) -> String {
        // No filter leaves any out, so all that are found show.
        let key = if self.searching || self.more { "showing.0.usages" } else { "found.0.usages" };
        message(key, &[&self.found.len().to_string()], cx)
    }

    /// The title: what is looked for, and where it is in gray, as a language's own title has them.
    fn title(&self) -> (String, String) {
        (self.usages.name.clone(), format!(" {}", self.usages.target().location.unwrap_or_default()))
    }

    fn header_insets(cx: &App) -> gpui::Edges<Pixels> {
        cx.theme().insets("ComplexPopup.Header.insets", jolt_ui::Insets::new(13, 20, 11, 15))
    }

    fn header_height(cx: &App) -> f32 {
        let (theme, insets) = (cx.theme(), Self::header_insets(cx));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        f32::from(insets.top) + metrics.height as f32 + f32::from(insets.bottom) + 1.
    }

    /// The parts' widths in the header: the title's and the status's.
    fn header_widths(&self, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..font.clone() };
        let (name, place) = self.title();
        let title = java_text_width(&name, &bold, theme.ui_font_size, window) + java_text_width(&place, &font, theme.ui_font_size, window);
        (title.ceil(), f32::from(java_string_width(&self.status(cx), &font, theme.ui_font_size, window)).ceil())
    }

    fn header_width(&self, window: &Window, cx: &App) -> f32 {
        let insets = Self::header_insets(cx);
        let (title, status) = self.header_widths(window, cx);
        let icon = if self.searching { ICON_SIZE + SMALL_GAP } else { 0. };
        f32::from(insets.left) + title + TITLE_GAP + icon + status + STATUS_GAP + action_toolbar::BUTTON_WIDTH + f32::from(insets.right)
    }

    /// The toolbar's insets: the text fields' border's, the line, and `ComplexPopup.innerBorderInsets`.
    fn toolbar_insets(cx: &App) -> gpui::Edges<Pixels> {
        let theme = cx.theme();
        let field = theme.insets("ComplexPopup.TextField.borderInsets", jolt_ui::Insets::new(0, 12, 0, 12));
        let right = f32::from(Self::header_insets(cx).right - field.right) as i32;
        let inner = theme.insets("ComplexPopup.innerBorderInsets", jolt_ui::Insets::new(6, 3, 6, right));
        gpui::Edges {
            top: inner.top,
            left: field.left + inner.left,
            bottom: inner.bottom + px(1. + TOOLBAR_MARGIN),
            right: field.right + inner.right,
        }
    }

    fn toolbar_height(cx: &App) -> f32 {
        let insets = Self::toolbar_insets(cx);
        f32::from(insets.top) + action_toolbar::BUTTON_HEIGHT + f32::from(insets.bottom)
    }

    fn scope_text(&self) -> SharedString {
        self.source.scope_name(self.scope).to_owned().into()
    }

    fn scope_button(&self) -> ActionButtonWithText {
        ActionButtonWithText::new("show-usages-scope", self.scope_text()).arrow()
    }

    fn toolbar_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let insets = Self::toolbar_insets(cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let options = f32::from(java_string_width(&options_text(cx), &font, theme.ui_font_size, window)).ceil();
        f32::from(insets.left)
            + self.actions(&WeakEntity::new_invalid(), cx).preferred_width(cx.theme())
            + self.scope_button().preferred_size(window, cx).0
            + 2. * TOOLBAR_GAP
            + options
            + action_toolbar::BUTTON_WIDTH
            + f32::from(insets.right)
    }

    /// The preview's least height.
    fn preview_minimum(&self, cx: &App) -> f32 {
        PREVIEW_LINES * f32::from(self.editor.read(cx).line_height(cx))
    }

    /// `setPopupSize`: sizes the columns for what they show, and the popup for the columns, its
    /// header and its toolbar, and the rows that fit on the screen, its top left at `origin`.
    fn preferred_size(&mut self, origin: Point<Pixels>, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let rows = self.rows.borrow();
        let mut columns = vec![0f32; if rows.iter().any(|row| row.usage().is_some()) { 4 } else { 1 }];
        let last = columns.len() - 1;
        for row in rows.iter() {
            for (column, width) in columns.iter_mut().enumerate() {
                *width = width.max(cell_width(row, column, last, self.short_path.get(), window, cx)).min(MAX_COLUMN_WIDTH);
            }
        }
        let count = rows.len();
        drop(rows);
        let shown = columns.iter().enumerate().map(|(index, width)| {
            // The last column takes the rest of the table's width.
            let most = if index == last { i32::MAX as f32 } else { *width };
            TableColumn::new("", *width).limits(width.min(MIN_COLUMN_WIDTH), most)
        });
        let shown = shown.collect();
        self.table.update(cx, |table, cx| table.set_columns(shown, cx));
        let width =
            columns.iter().sum::<f32>().max(self.header_width(window, cx)).max(self.toolbar_width(window, cx)).max(self.minimum_width);
        self.minimum_width = width;
        let fixed = Self::header_height(cx) + Self::toolbar_height(cx) + info_height(cx);
        let most = if self.settings.preview_source { MAX_ROWS_WITH_PREVIEW } else { MAX_ROWS };
        let screen = cx.primary_display().map(|display| display.visible_bounds());
        let screen = jolt_ui::popup_window::allowed_bounds(window, cx).or(screen);
        let room = screen.map_or(f32::MAX, |screen| f32::from(screen.bottom() - origin.y));
        let mut height = fitting_height(count, most, row_height(cx), fixed, room);
        if self.settings.preview_source {
            height += 1. + self.preview_height.unwrap_or(0.).max(self.preview_minimum(cx));
        }
        size(width, height)
    }

    /// Sizes the popup once its rows have changed, unless the user has sized it.
    fn update_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.outdated) {
            return;
        }
        let bounds = window.bounds();
        let wanted = self.preferred_size(bounds.origin, window, cx);
        if self.resized || self.given.is_some_and(|given| given.size() == wanted) {
            return;
        }
        self.given = Some(GivenSize::new(wanted, window.viewport_size().map(f32::from)));
        // `moveToFitScreen`.
        let origin = jolt_ui::popup_window::fitted(bounds.origin, wanted, window, cx);
        window.defer(cx, move |window, cx| {
            let shown = window.bounds();
            jolt_ui::window_mouse::move_window(window, shown, Bounds::new(origin, wanted.map(px)), cx);
        });
    }

    fn bounds_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let size = window.viewport_size().map(f32::from);
        if self.given.as_mut().is_some_and(|given| given.is_changed(size)) {
            self.resized = true;
            cx.notify();
        }
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let insets = Self::header_insets(cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let (_, status_width) = self.header_widths(window, cx);
        let gray = context_help(cx);
        let (name, place) = self.title();
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let width = f32::from(window.viewport_size().width);
        let pin_x = width - f32::from(insets.right) - action_toolbar::BUTTON_WIDTH;
        let status_x = pin_x - STATUS_GAP - status_width;
        let icon_x = status_x - SMALL_GAP - ICON_SIZE;
        let title_end = if self.searching { icon_x } else { status_x } - TITLE_GAP;
        let title_x = f32::from(insets.left);
        let line = |x: f32| {
            div()
                .absolute()
                .left(px(x))
                .top(insets.top + metrics.top_for_baseline(metrics.ascent))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
        };
        let title = jolt_ui::colored_text::fragments([Fragment::bold(name, foreground), Fragment::new(place, gray)], window, cx);
        let shortcut = ActionShortcuts::text("FindUsages", cx);
        let pin = ActionButton::new("usages-pin", "expui/general/openInToolWindow.svg")
            .help(
                HelpTooltip::new(
                    ActionTexts::message("messages.IdeBundle", "show.in.find.window.button.name", &[], cx).unwrap_or_default(),
                )
                .shortcut(shortcut),
            )
            .on_click(cx.listener(|this, _, _, cx| this.pin(cx)));
        // The row's cells centered, the pin button 2 lower (`UnscaledGaps(top = 2)`).
        let content = Self::header_height(cx) - 1.;
        let pin_y = ((content - action_toolbar::BUTTON_HEIGHT + 2.) / 2.).floor();
        let mouse = self.mouse.clone();
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(Self::header_height(cx)))
            .bg(theme.color_chain(&["ComplexPopup.Header.background", "Popup.background"], 0x2B2D30))
            .border_b_1()
            .border_color(separator_color(cx))
            // `WindowMoveListener` on the header.
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                window.prevent_default();
                mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx));
            })
            .child(line(title_x).w(px((title_end - title_x).max(0.))).h(metrics.line_height()).overflow_hidden().child(title))
            .when(self.searching, |header| {
                let icon_y = ((content - ICON_SIZE) / 2.).floor();
                header.child(div().absolute().left(px(icon_x)).top(px(icon_y)).size(px(ICON_SIZE)).child(self.progress_icon.clone()))
            })
            .child(line(status_x).text_color(gray).child(self.status(cx)))
            .child(
                div()
                    .absolute()
                    .left(px(pin_x))
                    .top(px(pin_y))
                    .w(px(action_toolbar::BUTTON_WIDTH))
                    .h(px(action_toolbar::BUTTON_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(pin),
            )
    }

    /// The toolbar's actions (`addGroupingActions`, the filters and `PreviewUsageAction`).
    fn actions(&self, this: &WeakEntity<Self>, cx: &App) -> ActionToolbar {
        let toggle = |id: &'static str| {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.toggle(id, cx))
        };
        let pressed = cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157);
        let merge = message("action.merge.same.line", &[], cx);
        let merge_shortcut = jolt_ui::keymap_text::shortcut_text(&[(true, false, false, false, "l")]);
        let mut toolbar = ActionToolbar::new("show-usages-toolbar").insets_x(0., 0.).height(action_toolbar::BUTTON_HEIGHT).button(
            ActionButton::new(MERGE_SAME_LINE, "expui/actions/filterdups.svg")
                .help(HelpTooltip::new(merge).shortcut(Some(merge_shortcut.into())))
                .selected(self.settings.filter_duplicated_line, pressed, None)
                .on_click(toggle(MERGE_SAME_LINE)),
        );
        for (id, (icon, icon_size)) in FILTERS.into_iter().zip(filters::ICONS) {
            toolbar = toolbar.button(
                ActionButton::new(id, jolt_icons::action_icon(icon).unwrap_or_default())
                    .icon_size(px(icon_size))
                    .action(id, TOOLBAR)
                    .selected(self.filters.shows(id), pressed, None)
                    .on_click(toggle(id)),
            );
        }
        let popup = this.clone();
        toolbar
            .button(
                ActionButton::new("show-usages-options", "expui/general/show.svg")
                    .help(HelpTooltip::new(message("show.options.action.group.text", &[], cx)))
                    .dropdown(true)
                    .on_click_bounds(move |bounds, window, cx| {
                        let position = gpui::point(bounds.left() + px(2.), bounds.bottom());
                        popup.update(cx, |this, cx| this.show_options(position, window, cx)).ok();
                    }),
            )
            .separator()
            .button(
                ActionButton::new(PREVIEW_SOURCE, "expui/general/previewHorizontally.svg")
                    .help(HelpTooltip::new(message("preview.usages.action.text", &["usages"], cx)))
                    .selected(self.settings.preview_source, pressed, None)
                    .on_click(toggle(PREVIEW_SOURCE)),
            )
    }

    /// The menu of what the rows show (`show.options.action.group.text`).
    fn show_options(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = |this: &Self, cx: &App| {
            let title = ActionTexts::text(SHORT_FILE_PATH, None, cx).unwrap_or_else(|| "Short File Path".into());
            let item = ListItem::new(SHORT_FILE_PATH, title).toggle(this.settings.show_short_file_path);
            vec![ListEntry::Header(message("show.options.action.group.text", &[], cx).into()), ListEntry::Item(item)]
        };
        let shown = entries(self, cx);
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| this.toggle(&id, cx);
        ContextMenu::show_list(self, |this| &mut this.popup, None, shown, position, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.popup, move |this, _, cx| entries(this, cx), window, cx);
    }

    /// The scopes under their button (`ScopeChooserGroup`).
    fn choose_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        for (index, name, icon) in self.source.all_scopes() {
            if self.source.local_changes == Some(index) {
                entries.push(ListEntry::Header("Local Changes".into()));
            }
            let mut item = ListItem::new(index.to_string(), name.to_owned());
            item.icon = icon.map(Into::into);
            entries.push(ListEntry::Item(item));
        }
        let button = self.scope_bounds.get();
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            let Ok(scope) = id.parse() else { return };
            // `FindUsagesSettings.setDefaultScopeName`.
            ProjectProperties::set(this.source.root(), SCOPE_KEY, this.source.scope_name(scope).into());
            this.set_scope(scope, cx);
        };
        ContextMenu::show_list_styled(self, |this| &mut this.popup, entries, position, ListStyle::actions(), chosen, window, cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let insets = Self::toolbar_insets(cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let actions = self.actions(&cx.weak_entity(), cx);
        let actions_width = actions.preferred_width(cx.theme());
        let bounds = self.scope_bounds.clone();
        let track = gpui::canvas(move |own, _, _| bounds.set(own), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let scope = self.scope_button().on_click(cx.listener(|this, _, window, cx| this.choose_scope(window, cx)));
        // `SettingsAction`.
        let settings = ActionButton::new("show-usages-settings", "expui/general/settings.svg")
            .help(
                HelpTooltip::new(message("action.text.usage.view.settings", &[], cx))
                    .shortcut(ActionShortcuts::text("ShowSettingsAndFindUsages", cx)),
            )
            .on_click(cx.listener(|this, _, _, cx| this.ask_options(cx)));
        let line = theme.insets("ComplexPopup.TextField.borderInsets", jolt_ui::Insets::new(0, 12, 0, 12));
        let label_top = ((action_toolbar::BUTTON_HEIGHT - metrics.height as f32) / 2.).floor();
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(Self::toolbar_height(cx)))
            .bg(popup_background(cx))
            .child(div().absolute().left(line.left).right(line.right).bottom(px(TOOLBAR_MARGIN)).h(px(1.)).bg(separator_color(cx)))
            .child(
                div()
                    .absolute()
                    .left(insets.left)
                    .right(insets.right)
                    .top(insets.top)
                    .h(px(action_toolbar::BUTTON_HEIGHT))
                    .flex()
                    .child(div().flex_none().w(px(actions_width)).child(actions))
                    .child(div().relative().flex_none().child(scope).child(track))
                    .child(div().flex_1().min_w(px(TOOLBAR_GAP)))
                    .child(
                        div()
                            .flex_none()
                            .mt(px(label_top) + metrics.top_for_baseline(metrics.ascent))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(context_help(cx))
                            .child(options_text(cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml(px(TOOLBAR_GAP))
                            .w(px(action_toolbar::BUTTON_WIDTH))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(settings),
                    ),
            )
    }

    /// The selected usage's file (`createPsiExtendedInfo`).
    fn info(&self, cx: &App) -> String {
        let row = self.table.read(cx).selected();
        let rows = self.rows.borrow();
        let Some(usage) = row.and_then(|row| rows.get(row)).and_then(Row::usage) else { return String::new() };
        let path = usage.path.strip_prefix(self.source.root()).unwrap_or(&usage.path);
        path.display().to_string()
    }

    /// The table, over the preview when that is on (`createSplitter`).
    fn render_content(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.settings.preview_source {
            return self.table.clone().into_any_element();
        }
        let fixed = Self::header_height(cx) + Self::toolbar_height(cx) + info_height(cx);
        let room = (f32::from(window.viewport_size().height) - fixed - 1.).max(1.);
        let least = self.preview_minimum(cx);
        let preview = self.preview_height.unwrap_or(least).min(room);
        let insets = cx.theme().insets("ComplexPopup.TextField.borderInsets", jolt_ui::Insets::new(0, 12, 0, 12));
        let this = cx.weak_entity();
        jolt_ui::splitter::Splitter::new("show-usages-splitter", true, 1. - preview / room, self.table.clone(), self.preview.clone())
            .minimum_sizes(row_height(cx), least)
            .on_moved(move |proportion, cx| {
                this.update(cx, |this, cx| {
                    this.preview_height = Some(((1. - proportion) * room).round());
                    cx.notify();
                })
                .ok();
            })
            .divider_color(separator_color(cx))
            .blind_zone(f32::from(insets.left), f32::from(insets.right))
            .into_any_element()
    }

    fn minimum_size(cx: &App) -> Size<f32> {
        size(MIN_COLUMN_WIDTH, Self::header_height(cx) + Self::toolbar_height(cx) + info_height(cx) + row_height(cx))
    }
}

impl Render for ShowUsages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_size(window, cx);
        let header = self.render_header(window, cx);
        let toolbar = self.render_toolbar(cx);
        let content = self.render_content(window, cx);
        let info = info_row(&self.info(cx), None, cx);
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(popup_background(cx))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .child(header)
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(content))
            .child(info)
            .child(resize_zones(&self.mouse, Self::minimum_size(cx)))
    }
}

/// `FindUsagesOptions.generateUsagesString` of a plain search: AnalysisBundle
/// `find.usages.panel.title.usages`.
fn options_text(_: &App) -> SharedString {
    "Usages".into()
}

fn popup_background(cx: &App) -> gpui::Hsla {
    cx.theme().color_or("Popup.background", 0x2B2D30)
}

/// `CustomFrameDecorations.separatorForeground`: `JBUI.CurrentTheme.Separator.color`.
fn separator_color(cx: &App) -> gpui::Hsla {
    cx.theme().color_or("Separator.separatorColor", 0x393B40)
}

/// `JBUI.CurrentTheme.ContextHelp.FOREGROUND`.
fn context_help(cx: &App) -> gpui::Hsla {
    cx.theme().color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91)
}

/// `UsageTreeColors.NUMBER_OF_USAGES_ATTRIBUTES`: `NamedColorUtil.getInactiveTextColor`.
fn gray(theme: &jolt_ui::Theme) -> gpui::Hsla {
    theme.color_or("Component.infoForeground", 0x868A91)
}

fn row_height(cx: &App) -> f32 {
    f32::from(jolt_ui::current_theme::list::row_height(cx.theme()))
}

/// `getPreferredBounds`' height for `count` rows, `most` of which show, with `fixed` around them:
/// half a row more hints at those that don't, and where that is more than `room`, as many whole
/// rows as fit.
fn fitting_height(count: usize, most: usize, row: f32, fixed: f32, room: f32) -> f32 {
    let shown = count.min(most);
    let half = (row / 2.).floor();
    let height = shown as f32 * row + fixed + if shown < count { half } else { ROOM_UNDER_ROWS };
    if height <= room {
        return height;
    }
    let fixed = fixed + half;
    ((room - fixed) / row).floor().max(1.) * row + fixed
}

/// The room before the first column's cells: `Popup.Selection.leftRightInset` and `innerInsets`.
fn first_column_width(cx: &App) -> f32 {
    let theme = cx.theme();
    let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
    theme.int("Popup.Selection.leftRightInset", 8) as f32 + f32::from(inner.left)
}

/// Marks what the speed search matches (`applySpeedSearchHighlighting`).
fn highlight(cell: ColoredCell, count: usize, matcher: Option<&MinusculeMatcher>) -> ColoredCell {
    let text = cell.main_text(count);
    let ranges = matcher.and_then(|matcher| matcher.matching_fragments(&text)).unwrap_or_default();
    // The matcher counts characters.
    let byte = |at: usize| text.char_indices().nth(at).map_or(text.len(), |(index, _)| index);
    let ranges: Vec<_> = ranges.into_iter().map(|range| byte(range.start)..byte(range.end)).collect();
    cell.highlight_matches(count, &ranges)
}

/// A cell of a usage's row; none for the first column, which is empty.
fn usage_cell(usages: &[Usage], column: usize, short_path: bool, selected: Option<gpui::Hsla>, cx: &App) -> Option<(ColoredCell, usize)> {
    let theme = cx.theme();
    let (cell, usage) = (ColoredCell::new(row_height(cx)), usages.first()?);
    Some(match column {
        1 => {
            // The group's file status color.
            let status = crate::file_statuses::FileStatuses::color(&usage.path, cx);
            let color = selected.or(status).unwrap_or_else(|| theme.color_or("Table.foreground", 0xD1D3D9));
            let name = Fragment::new(Row::file_name(usage, short_path), color);
            (cell.icon(crate::project_view::file_icon_for(&usage.path)).append(name), 1)
        }
        2 => {
            let gray = selected.unwrap_or_else(|| gray(theme));
            (cell.append(Fragment::new((usage.line + 1).to_string(), gray)), 1)
        }
        3 => {
            let chunks: Vec<_> = snippet::fragments(Row::snippet(usages), selected, cx)
                .map(|(fragment, matched)| if matched { fragment.weight(FontWeight::SEMIBOLD) } else { fragment })
                .collect();
            let count = chunks.len();
            (cell.icon_slot(ICON_SIZE).append_all(chunks), count)
        }
        _ => return None,
    })
}

fn text_cell(parts: &[(String, bool)], color: gpui::Hsla, cx: &App) -> ColoredCell {
    let parts =
        parts.iter().map(|(text, bold)| if *bold { Fragment::bold(text.clone(), color) } else { Fragment::new(text.clone(), color) });
    ColoredCell::new(row_height(cx)).append_all(parts)
}

/// `columnMaxWidth` for one row. A row that spans the table counts in its last column only
/// (`textComponentSpanningWholeRow`).
fn cell_width(row: &Row, column: usize, last: usize, short_path: bool, window: &Window, cx: &App) -> f32 {
    match row {
        Row::Text(_, parts) if column == last => first_column_width(cx) + text_cell(parts, gpui::black(), cx).preferred_width(window, cx),
        Row::Text(..) => 0.,
        Row::Usage(usages, current) => match usage_cell(usages, column, short_path, None, cx) {
            None => first_column_width(cx),
            Some((cell, _)) if column == 3 => {
                cell.preferred_width(window, cx)
                    + TEXT_PADDING
                    + first_column_width(cx)
                    + if *current { current_tag_width(window, cx) } else { 0. }
            }
            Some((cell, _)) => cell.preferred_width(window, cx),
        },
    }
}

/// `JBFont.medium`.
fn tag_font_size(cx: &App) -> Pixels {
    cx.theme().ui_font_size - px(1.)
}

fn current_text(cx: &App) -> String {
    find_message("show.usages.current.usage.label", &[], cx)
}

/// The width of the tag, its offset before it.
fn current_tag_width(window: &Window, cx: &App) -> f32 {
    let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
    let text = java_text_width(&current_text(cx), &font, tag_font_size(cx), window);
    (TAG_OFFSET + 2. * TAG_INSETS.0 + 2. * jolt_ui::colored_text::TEXT_BORDER + text).ceil()
}

/// `RoundedColoredComponent`: "Current" at the row's end.
fn current_tag(window: &Window, cx: &App) -> gpui::AnyElement {
    let theme = cx.theme();
    let size = tag_font_size(cx);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let baseline = metrics.colored_component_baseline(row_height(cx) as i32);
    let top = (baseline - metrics.ascent) as f32 - TAG_INSETS.1;
    // `JBUI.CurrentTheme.List.Tag`.
    let background = theme.color_chain(&["List.Tag.background", "Tag.background"], 0x393B40);
    let foreground = theme.color_chain(&["List.Tag.foreground", "Tag.foreground"], 0xA8ADBD);
    div()
        .relative()
        .flex_none()
        .w(px(current_tag_width(window, cx)))
        .h_full()
        .child(
            div()
                .absolute()
                .left(px(TAG_OFFSET))
                .right_0()
                .top(px(top))
                .h(px(metrics.height as f32 + 2. * TAG_INSETS.1))
                .rounded(px(TAG_ARC / 2.))
                .bg(background),
        )
        .child(
            div()
                .absolute()
                .left(px(TAG_OFFSET + TAG_INSETS.0 + jolt_ui::colored_text::TEXT_BORDER))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .text_size(size)
                .text_color(foreground)
                .whitespace_nowrap()
                .child(current_text(cx)),
        )
        .into_any_element()
}

fn look(hover_selects: bool, cx: &App) -> TableLook {
    let theme = cx.theme();
    TableLook {
        header: false,
        row_height: Some(row_height(cx)),
        hover: false,
        panel_selection: Some((theme.int("Popup.Selection.leftRightInset", 8) as f32, theme.int("Popup.Selection.arc", 8) as f32)),
        background: Some(popup_background(cx)),
        selection_focused: true,
        hover_selects,
        ..Default::default()
    }
}

/// `ShowUsagesTable`, with the empty border at the rows' ends.
fn usages_table(rows: Rc<RefCell<Vec<Row>>>, short_path: Rc<Cell<bool>>, hover_selects: bool, cx: &mut Context<Table>) -> Table {
    let (shown, spanning, texts, short) = (rows.clone(), rows.clone(), rows, short_path.clone());
    let mut table = Table::new(
        vec![TableColumn::new("", 0.)],
        move |row, column, state: CellState, window, cx| {
            let rows = shown.borrow();
            let selected = state.selected.then_some(state.foreground);
            match rows.get(row) {
                Some(Row::Text(_, parts)) => {
                    let cell = text_cell(parts, state.foreground, cx);
                    let left = px(first_column_width(cx));
                    Rc::new(move |_, _| div().size_full().pl(left).child(cell.clone()).into_any_element())
                }
                Some(Row::Usage(usages, current)) => {
                    let Some((cell, count)) = usage_cell(usages, column, short_path.get(), selected, cx) else {
                        return jolt_ui::tree::paint_nothing();
                    };
                    let cell = highlight(cell, count, state.speed_search.as_deref());
                    // `MyLayout`: a file's cell, no taller than it prefers, keeps the place of one centered
                    // but gets the row's height.
                    let top = if column == 1 { ((row_height(cx) - ColoredCell::preferred_height(cx)) / 2.).floor() } else { 0. };
                    let tag = (*current && column == 3).then(|| current_tag_width(window, cx));
                    let right = px(if column == 3 { first_column_width(cx) } else { 0. });
                    Rc::new(move |window, cx| {
                        div()
                            .size_full()
                            .flex()
                            .pr(right)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .child(div().relative().top(px(top)).size_full().child(cell.clone())),
                            )
                            .children(tag.map(|_| current_tag(window, cx)))
                            .into_any_element()
                    })
                }
                None => jolt_ui::tree::paint_nothing(),
            }
        },
        cx,
    );
    table.set_look(look(hover_selects, cx));
    table.set_expandable_items_enabled(false, cx);
    table.set_spanning_rows(move |row| matches!(spanning.borrow().get(row), Some(Row::Text(..))));
    // `MySpeedSearch.getElementText`: the file's group and the usage's plain text.
    table.set_search_text(move |row, _| match texts.borrow().get(row)? {
        Row::Usage(usages, _) => {
            let text: String = Row::snippet(usages).iter().map(|chunk| chunk.text.as_str()).collect();
            Some(format!("{} {text}", Row::file_name(&usages[0], short.get())))
        }
        Row::Text(..) => Some(String::new()),
    });
    table
}

/// A popup's search, to run it again (`showDialogAndRestart`).
struct Restart {
    usages: LanguageUsages,
    scope: usize,
    area: WeakEntity<EditorArea>,
}

impl Restart {
    /// Asks for the options, then shows the usages over `editor`.
    fn ask(&self, source: SearchSource, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let (usages, area) = (self.usages.clone(), self.area.clone());
        let show = move |source, scope, window: &mut Window, cx: &mut App| show(usages, source, scope, area, editor, window, cx);
        super::options_dialog::show(self.usages.name.clone(), source, self.scope, false, window, show, cx);
    }
}

/// The hint that goes over `editor` instead of the popup (`cancelAndShowHint`): `text`, where the action would look if it
/// were invoked again, and a link to the options.
fn usages_hint(text: String, again: Option<String>, restart: Restart, editor: &Entity<Editor>, cx: &App) -> EditorHint {
    let editor = editor.downgrade();
    let run = move |window: &mut Window, cx: &mut App| {
        let Some((area, editor)) = restart.area.upgrade().zip(editor.upgrade()) else { return };
        let source = area.read(cx).search_everywhere(cx).0;
        restart.ask(source, editor, window, cx);
    };
    let link = HintLink {
        text: message("link.display.name.find.options", &[], cx).into(),
        suffix: options_shortcut(cx),
        run: Rc::new(run),
        is_gray: false,
    };
    EditorHint::new(text, Position::Above).paragraph(again).link(link)
}

/// The shortcut of the options after a link to them.
pub(crate) fn options_shortcut(cx: &App) -> SharedString {
    let shortcut = ActionShortcuts::text("ShowSettingsAndFindUsages", cx);
    shortcut.map(|shortcut| format!("\u{a0}({shortcut})").into()).unwrap_or_default()
}

/// Shows the usages of a name over `editor`, whose window is `window` (`showElementUsages`): once
/// they are found or have taken a while, unless there is at most one place to go to.
pub(crate) fn show(
    usages: LanguageUsages,
    source: SearchSource,
    scope: usize,
    area: WeakEntity<EditorArea>,
    editor: Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) {
    let frame = window.window_handle();
    // `guessBestPopupLocation`.
    let origin = window.bounds().origin + editor.read(cx).popup_position(cx);
    let popup = cx.new(|cx| ShowUsages::new(usages, source, scope, area, editor, frame, cx));
    let (sender, ended) = futures::channel::oneshot::channel();
    popup.update(cx, |popup, cx| {
        popup.ended = Some(sender);
        popup.search(cx);
    });
    window
        .spawn(cx, async move |cx| {
            let delay = cx.background_executor().timer(SHOW_DELAY);
            futures::future::select(ended, std::pin::pin!(delay)).await;
            cx.update(|window, cx| {
                let settled = popup.update(cx, |popup, cx| !popup.searching && popup.settle(cx));
                if !settled {
                    open(popup, origin, window, cx);
                }
            })
            .ok();
        })
        .detach();
}

fn open(popup: Entity<ShowUsages>, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let size = popup.update(cx, |popup, cx| {
        let size = popup.preferred_size(origin, window, cx);
        (popup.given, popup.outdated) = (Some(GivenSize::new(size, size)), false);
        size
    });
    let origin = jolt_ui::popup_window::fitted(origin, size, window, cx);
    let display = window.display(cx).or_else(|| cx.primary_display()).map(|display| display.id());
    let bounds = Bounds::new(origin, size.map(px));
    let options = jolt_ui::popup_window::resizable_options(window, bounds, display, ShowUsages::minimum_size(cx));
    let border = jolt_ui::popup_window::default_border(cx);
    let owned = jolt_ui::popup_window::Owned::by(window);
    cx.open_window(options, move |window, cx| {
        jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            owned.hold_in(window, cx);
            cx.observe_window_bounds(window, |this, window, cx| this.bounds_changed(window, cx)).detach();
            cx.subscribe_in(&this.table, window, |this, _, event, _, cx| match event {
                TableEvent::SelectionChanged(_) => {
                    this.update_preview(cx);
                    cx.notify();
                }
                TableEvent::Clicked { row, modifiers, count } if !modifiers.modified() => {
                    // With the preview a click only selects.
                    if !this.settings.preview_source || *count == 2 {
                        this.choose(*row, cx);
                    }
                }
                _ => {}
            })
            .detach();
            // `cancelOnClickOutside`, but for a list the popup shows itself. Which window is active
            // is known once that settles.
            cx.observe_window_activation(window, move |_, window, cx| {
                if window.is_window_active() {
                    return;
                }
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    this.update_in(cx, |this, _, cx| {
                        if !this.popup.is_open() && cx.active_window() != Some(own) {
                            this.close(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let focus = popup.focus_handle(cx);
        window.focus(&focus, cx);
        popup
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage_view::model::UsageKind;

    fn usage(path: &str, line: usize, start: usize) -> Usage {
        Usage {
            id: 0,
            path: Arc::new(path.into()),
            name: path.into(),
            line,
            range: start..start + 3,
            kind: UsageKind::Unclassified,
            snippet: Vec::new(),
            merged_snippet: None,
            file_icon: true,
            excluded: false,
        }
    }

    #[test]
    fn usages_of_a_line_share_a_row() {
        let usages = [usage("/a", 1, 10), usage("/a", 1, 20), usage("/a", 2, 30), usage("/b", 2, 30)];
        let shown = |merge| {
            let rows = usage_rows(&usages, merge, Some((Path::new("/a"), 23)));
            let shown = rows.iter().map(|row| match row {
                Row::Usage(usages, current) => (usages.len(), *current),
                Row::Text(..) => unreachable!(),
            });
            shown.collect::<Vec<_>>()
        };
        assert_eq!(shown(true), [(2, true), (1, false), (1, false)]);
        assert_eq!(shown(false), [(1, false), (1, true), (1, false), (1, false)]);
    }

    #[test]
    fn the_popup_is_as_tall_as_its_rows() {
        // The reference's four usages.
        assert_eq!(fitting_height(4, MAX_ROWS, 24., 116., 1000.), 216.);
        // Half a row of those that don't show.
        assert_eq!(fitting_height(40, MAX_ROWS, 24., 116., 1000.), 30. * 24. + 116. + 12.);
        // Whole rows on a small screen, and at least one.
        assert_eq!(fitting_height(40, MAX_ROWS, 24., 116., 300.), 7. * 24. + 128.);
        assert_eq!(fitting_height(40, MAX_ROWS, 24., 116., 50.), 24. + 128.);
    }
}
