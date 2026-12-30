// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/frontend/src/ui/SePopupContentPane.kt
// - platform/searchEverywhere/frontend/src/ui/SePopupHeaderPane.kt
// - platform/searchEverywhere/frontend/src/ui/SeTextField.kt
// - platform/searchEverywhere/frontend/src/ui/SeResultJBList.kt
// - platform/searchEverywhere/frontend/src/ui/resultListEventHandlingUtils.kt
// - platform/searchEverywhere/frontend/src/vm/SePopupVm.kt
// - platform/searchEverywhere/frontend/src/SeEmptyResultInfoProvider.kt
// - platform/searchEverywhere/frontend/src/tabs/text/SeTextTabEmptyResultInfoProvider.kt
// - platform/searchEverywhere/frontend/src/tabs/text/SeTextFilterEditor.kt
// - platform/searchEverywhere/frontend/src/SeFrontendService.kt (the popup's position)
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/footer/ExtendedInfoImpl.kt
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/ScopeChooserAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/HintHelper.kt
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/PreviewAction.kt
// - platform/lang-impl/src/com/intellij/find/impl/JComboboxAction.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/TabbedPaneHeader.kt
// - platform/platform-impl/src/com/intellij/ui/searchComponents/ExtendableSearchTextField.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.BigPopup)

//! Search Everywhere (`SePopupContentPane`): the tabs and their filter toolbar in the header, the
//! search field under it, and the results once there is something to search for, with what the
//! selected one is below them.

mod actions;
mod files;
mod filter;
mod find_window;
mod history;
mod rows;
mod shortener;
mod symbols;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::FutureExt as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, SharedString, Styled, Task, WeakEntity, Window, div, px,
};
use jolt_settings::SearchEverywherePreview;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::field_extensions::Extension;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu};
use jolt_ui::popup_window::GivenSize;
use jolt_ui::search_field::SearchFieldWithExtension;
use jolt_ui::status_text::StatusLine;
use jolt_ui::tabbed_pane::{self, TabbedPane};
use jolt_ui::table::{Table, TableColumn, TableEvent, TableLook};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActionButton, ActionButtonWithText, ActiveTheme, FontMetrics};

use crate::documentation_popup::{Request, SearchDocumentation};
use crate::editor_area::EditorArea;
use crate::find_files::{ALL_PLACES, FindModel, FindRequest, PROJECT_FILES, SearchSource, TextScan};
use crate::language_servers::LanguageServers;
use crate::usage_preview::{Previewed, UsagePreview, WHOLE_FILE};
use actions::ActionItem;
use files::Listed;
use filter::{Hidden, OpenFilter};
pub(crate) use find_window::TabResults;
use history::HistoryIterator;
use rows::Row;
pub(crate) use rows::user_home_relative;
use symbols::SymbolItem;
pub(crate) use symbols::icon as symbol_icon;

/// `SearchEverywhereUI.SPLITTER_SERVICE_KEY`, and the proportion without one saved
/// (`createSplitter`).
const SPLITTER_SERVICE_KEY: &str = "search.everywhere.splitter";
const SPLITTER_PROPORTION: f32 = 0.33;
/// The results' scroll pane's minimum height: its scroll bar's (Swing's `JScrollBar`), the
/// viewport's being less. The preview has none.
const RESULTS_MINIMUM_HEIGHT: f32 = 5.;

/// `search.everywhere.new.minimum.width`.
const MIN_WIDTH: f32 = 700.;
/// `getMinimumSize`: how much taller than the compact popup the expanded one is at least.
const MIN_RESULTS_HEIGHT: f32 = 100.;
/// `SeFrontendService.POPUP_LOCATION_SETTINGS_KEY`.
const POPUP_LOCATION_KEY: &str = "search.everywhere.popup";
/// `ExtendableSearchTextField.getPreferredSize`: at least 29 tall.
const FIELD_HEIGHT: f32 = 29.;
/// The search field's wrapper border (`JBUI.Borders.empty(3, 5)`).
const FIELD_WRAPPER_Y: f32 = 3.;
const FIELD_WRAPPER_X: f32 = 5.;
/// `HintHelper`: the hint's insets, to line it up with the field's text.
const HINT_INSET: f32 = 3.;
/// `SeResultJBList`'s insets above and below the rows.
const LIST_INSET_Y: f32 = 4.;
/// The extended info row's insets (`JBUI.Borders.empty(8, 12)`), and the gap between its link and
/// the link's shortcut (`BorderLayout(2, 0)`, whose gap counts for each of them).
const INFO_INSET_Y: f32 = 8.;
const INFO_INSET_X: f32 = 12.;
const INFO_GAP: f32 = 4.;
/// `ActionLink`'s insets at its sides, the focus border's.
const LINK_INSET: f32 = 1.;
/// `ExtendedInfoComponent`: the longest text it shows.
const INFO_MAX_LENGTH: usize = 80;
/// `ComboboxActionComponent.getPreferredSize`'s width.
const MASK_WIDTH: f32 = 125.;
/// ...and its height: `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`'s with the box's insets.
const MASK_HEIGHT: f32 = 22. + 2. * 3.;
/// ...and its `maximumRowCount`.
const MASK_ROWS: usize = 12;
/// `SePopupContentPane.scrollList`: a page is this much less than the rows in view.
const PAGE_OVERLAP: usize = 4;
/// The results are loaded on when less than half the view, or this much, is left below it.
const LOAD_MORE_REST: f32 = 50.;
/// The rows of text a page of the search brings.
const TEXT_PAGE: usize = 50;
/// `ScopeChooserAction.actionPerformed`'s `setMaxRowCount`.
const SCOPE_ROWS: usize = 10;

const ALL: &str = "AllTab";
const FILES: &str = "FileSearchEverywhereContributor";
const ACTIONS: &str = "ActionSearchEverywhereContributor";
const TEXT: &str = "TextSearchContributor";
const CLASSES: &str = "ClassSearchEverywhereContributor";
const SYMBOLS: &str = "SymbolSearchEverywhereContributor";

/// How long other results wait for the language servers', so that the list rarely changes after it shows.
const SYMBOLS_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// A tab (`SeTab`): its id and name.
#[derive(Clone)]
pub(crate) struct Tab {
    pub id: &'static str,
    pub name: SharedString,
}

/// The tabs in their order (`SeTabsCustomizer`'s defaults with the providers IntelliJ has).
pub(crate) fn tabs() -> Vec<Tab> {
    [
        ("AllTab", "All"),
        ("ClassSearchEverywhereContributor", "Classes"),
        ("FileSearchEverywhereContributor", "Files"),
        ("SymbolSearchEverywhereContributor", "Symbols"),
        ("ActionSearchEverywhereContributor", "Actions"),
        ("TextSearchContributor", "Text"),
    ]
    .into_iter()
    .map(|(id, name)| Tab { id, name: name.into() })
    .collect()
}

/// `ModifierKeyDoubleClickHandler` for Shift: pressed, released, pressed and released again,
/// each within 300ms of the last, with no other modifier; a key just before the first press (under
/// 100ms) or between them spoils it.
#[derive(Default)]
pub(crate) struct DoubleShift {
    shift: bool,
    first_pressed: bool,
    first_released: bool,
    second_pressed: bool,
    last: Option<std::time::Instant>,
    other_key: Option<std::time::Instant>,
}

impl DoubleShift {
    const STEP: std::time::Duration = std::time::Duration::from_millis(300);
    const OTHER_KEY: std::time::Duration = std::time::Duration::from_millis(100);

    fn reset(&mut self) {
        self.first_pressed = false;
        self.first_released = false;
        self.second_pressed = false;
    }

    /// Another key went down.
    pub fn key_pressed(&mut self) {
        self.other_key = Some(std::time::Instant::now());
        self.reset();
    }

    /// The modifiers changed; whether that completes the gesture.
    pub fn modifiers_changed(&mut self, modifiers: gpui::Modifiers) -> bool {
        let now = std::time::Instant::now();
        let was = std::mem::replace(&mut self.shift, modifiers.shift);
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            self.reset();
            return false;
        }
        if was == modifiers.shift {
            return false;
        }
        if self.first_pressed && self.last.is_some_and(|last| now - last > Self::STEP) {
            self.reset();
        }
        if modifiers.shift {
            if !self.first_pressed {
                if self.other_key.is_some_and(|other| now - other < Self::OTHER_KEY) {
                    return false;
                }
                self.first_pressed = true;
            } else if self.first_released {
                self.second_pressed = true;
            } else {
                self.reset();
            }
        } else if self.first_pressed && !self.first_released {
            self.first_released = true;
        } else if self.second_pressed {
            self.reset();
            return true;
        } else {
            self.reset();
        }
        self.last = Some(now);
        false
    }
}

/// What the popup asks of the window it was opened from.
pub(crate) enum Choice {
    /// Opens a file, at an offset or a line and column, in the editor or a split to its right.
    Open { path: PathBuf, place: Place, split: bool },
    /// Selects a folder in the Project tool window (`PsiDirectory.navigate`).
    Select(PathBuf),
    /// Runs an action.
    Perform(SharedString),
    /// Asks for a keyboard shortcut for an action.
    AssignShortcut(SharedString),
    /// Find in Files for this text.
    FindInFiles(String),
    /// The results in the Find tool window.
    ShowResults(TabResults),
    /// The search in files' options were changed.
    Options(FindModel),
}

#[derive(Clone, Copy)]
pub(crate) enum Place {
    AsItWas,
    Offset(usize),
    Line(usize, usize),
    /// As a language server has it.
    Position(jolt_lsp::types::Position),
}

/// The popup as it was last sized.
struct Shown {
    /// `isCompactViewMode`.
    compact: bool,
    size: GivenSize,
}

pub(crate) type OnChoice = Rc<dyn Fn(Choice, &mut App)>;

/// A tab's filter: the scope it searches ("Include non-project items" and "Include disabled
/// actions" stand for All Places), and whether it may widen by itself when nothing is found.
#[derive(Clone)]
struct TabFilter {
    scope: usize,
    auto_toggle: bool,
    last_not_found: Option<String>,
}

impl TabFilter {
    fn everywhere(&self) -> bool {
        self.scope == ALL_PLACES
    }
}

/// What the rows' renderer reads.
#[derive(Default)]
struct Results {
    rows: Vec<Row>,
    query: String,
}

/// The selected result's info (`ExtendedInfoComponent`): its text, and whether it is an action.
#[derive(Clone, Default)]
struct Info {
    text: String,
    action: bool,
}

/// A scope's files, listed once while the popup shows: a search that is cancelled doesn't take the
/// listing with it.
type Listing = futures::future::Shared<Task<Arc<Listed>>>;

pub(crate) struct SearchEverywhere {
    tabs: Vec<Tab>,
    selected: usize,
    filters: Vec<TabFilter>,
    hidden: Hidden,
    /// The Filter button's popup, and the list in it.
    filter_popup: Option<OpenFilter>,
    filter_chooser: Option<gpui::EntityId>,
    filter_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    field: Entity<TextField>,
    mask: Entity<ComboBox>,
    source: SearchSource,
    servers: WeakEntity<LanguageServers>,
    model: FindModel,
    /// The scopes' files, once listed.
    lists: HashMap<usize, Listing>,
    /// Whether the field shows that a search runs (`HintHelper.setSearchInProgress`): until it has
    /// results, or has none.
    in_progress: bool,
    progress_icon: Entity<jolt_ui::spinning_icon::SpinningIcon>,
    /// Where the search field was last painted.
    field_place: Rc<Cell<gpui::Bounds<gpui::Pixels>>>,
    results: Rc<RefCell<Results>>,
    table: Entity<Table>,
    loading_icon: Entity<jolt_ui::spinning_icon::SpinningIcon>,
    /// The search under way, and a flag that stops its background part.
    search: Option<Task<()>>,
    /// The search for all but symbols goes on.
    searching: bool,
    /// Symbols still to come, after the other results.
    symbols: Option<Task<()>>,
    /// The rows are this search's, not those of the one before.
    fresh: bool,
    /// Loads the file a symbol to preview is in.
    placing: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    /// The search has ended, though more text may be loaded (`isSearchCompleted`).
    completed: bool,
    /// Where the text search goes on.
    scan: Option<TextScan>,
    info: Option<Info>,
    /// The selected result's preview, under the results.
    preview: Entity<UsagePreview>,
    proportion: f32,
    history: HistoryIterator,
    /// The scope chooser's or the history's popup.
    popup: ContextMenu,
    scope_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    window: Option<gpui::AnyWindowHandle>,
    closed: bool,
    /// Quick documentation of the selected result (`quickDocPopup`), once it was asked for.
    documentation: Option<Entity<SearchDocumentation>>,
    on_choice: OnChoice,
    /// The project's window, which the popup is over.
    frame: gpui::AnyWindowHandle,
    mouse: Entity<WindowMouse>,
    /// `popupExtendedSize`: the size the popup has expanded, once the user has resized one.
    extended_size: Option<gpui::Size<f32>>,
    shown: Option<Shown>,
    /// The width the header's tabs and buttons need.
    header_width: Rc<std::cell::Cell<f32>>,
    _keys: gpui::Subscription,
}

impl Focusable for SearchEverywhere {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

/// `JComboboxAction.emptyText`.
fn mask_text(cx: &App) -> String {
    find_message("se.text.header.action.all.filetypes", cx)
}

impl SearchEverywhere {
    fn new(
        tab: &str,
        initial: Option<String>,
        source: SearchSource,
        servers: WeakEntity<LanguageServers>,
        model: FindModel,
        area: WeakEntity<EditorArea>,
        on_choice: OnChoice,
        frame: gpui::AnyWindowHandle,
        extended_size: Option<gpui::Size<f32>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let tabs = tabs();
        let selected = tabs.iter().position(|candidate| candidate.id == tab).unwrap_or(0);
        let history = HistoryIterator::new(source.root(), tabs[selected].id, cx);
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            // The results move on Up and Down, their groups on Page Up and Page Down.
            field.claim_keys(&["up", "down", "pageup", "pagedown", "alt-up", "alt-down"]);
            field
        });
        // `SeTextField.configure`: the text it was opened with, else the tab's last search, selected.
        let mut history = history;
        let text = initial.filter(|text| !text.is_empty()).unwrap_or_else(|| history.next());
        field.update(cx, |field, cx| {
            field.set_text(&text, cx);
            field.select_all(cx);
        });
        cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.text_changed(cx)).detach();
        // `ComboboxActionComponent`: "All file types", then the recent masks.
        let all_types = mask_text(cx);
        let masks: Vec<SharedString> =
            std::iter::once(all_types.clone()).chain(crate::find_files::recent_masks(cx)).map(Into::into).collect();
        let shown = model.file_mask().map_or(all_types, str::to_owned);
        let mask = cx.new(|cx| {
            let mut mask = ComboBox::editable(masks, &shown, cx);
            mask.set_default_renderer();
            mask.set_maximum_rows(MASK_ROWS);
            mask.set_basic_editor();
            mask.set_width(MASK_WIDTH);
            mask.set_height(MASK_HEIGHT);
            mask
        });
        if let Some(editor) = mask.read(cx).editor().cloned() {
            cx.subscribe(&editor, |this, _, _: &TextFieldEvent, cx| this.mask_changed(cx)).detach();
        }
        cx.subscribe(&mask, |this, _, _: &jolt_ui::combo_box::ComboBoxEvent, cx| this.mask_changed(cx)).detach();
        let results: Rc<RefCell<Results>> = Rc::default();
        let table = cx.new(|cx| results_table(results.clone(), source.root().to_owned(), cx));
        let this = cx.weak_entity();
        table.update(cx, |table, _| {
            table.set_empty_lines(move |cx| this.upgrade().map(|popup| popup.read(cx).empty_lines(&this, cx)).unwrap_or_default());
        });
        let this = cx.weak_entity();
        // `registerCustomShortcutSet`: the popup's shortcuts come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        // `refreshPresentations`, after a toggle was performed.
        crate::main_menu::observe(cx, |this, cx| {
            for row in &mut this.results.borrow_mut().rows {
                if let Row::Action(action) = row {
                    action.refresh(cx);
                }
            }
            this.table.update(cx, |_, cx| cx.notify());
        });
        let filter = TabFilter { scope: PROJECT_FILES, auto_toggle: true, last_not_found: None };
        let mut popup = Self {
            filters: vec![filter; tabs.len()],
            hidden: Hidden::load(source.root()),
            filter_popup: None,
            filter_chooser: None,
            filter_bounds: Rc::default(),
            tabs,
            selected,
            field,
            mask,
            source,
            servers,
            model,
            lists: HashMap::new(),
            results,
            table,
            loading_icon: cx.new(|_| Default::default()),
            in_progress: false,
            progress_icon: cx.new(|_| Default::default()),
            field_place: Rc::default(),
            search: None,
            searching: false,
            symbols: None,
            fresh: false,
            placing: None,
            cancel: Arc::default(),
            completed: true,
            scan: None,
            info: None,
            preview: cx.new(|_| UsagePreview::renderer(area)),
            proportion: jolt_settings::AppProperties::get(SPLITTER_SERVICE_KEY)
                .and_then(|value| value.as_f64())
                .map_or(SPLITTER_PROPORTION, |value| value as f32),
            history,
            popup: ContextMenu::default(),
            scope_bounds: Rc::default(),
            window: None,
            documentation: None,
            frame,
            mouse: cx.new(|_| WindowMouse::default()),
            extended_size,
            shown: None,
            header_width: Default::default(),
            closed: false,
            on_choice,
            _keys: keys,
        };
        popup.search(cx);
        popup
    }

    fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().to_owned()
    }

    fn filter(&mut self) -> &mut TabFilter {
        &mut self.filters[self.selected]
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        // `lastNotFoundString`: a filter that widened by itself narrows again, unless the new text
        // goes on from the one that wasn't found.
        let query = self.query(cx);
        let filter = self.filter();
        if let Some(last) = filter.last_not_found.take() {
            if last.chars().count() > 1 && query.contains(&last) {
                filter.last_not_found = Some(last);
            } else {
                filter.scope = PROJECT_FILES;
            }
        }
        self.search(cx);
    }

    /// `rebuild`: the mask's text is the model's file filter, none while it says all types.
    fn mask_changed(&mut self, cx: &mut Context<Self>) {
        // `findModelObserver` selects the mask the text has just set.
        self.mask.update(cx, |mask, cx| mask.commit_text(cx));
        let text = self.mask.read(cx).selected_text(cx).to_string();
        let mask = (!text.trim().is_empty() && text != mask_text(cx)).then_some(text);
        if self.model.file_mask() != mask.as_deref() {
            self.model.set_file_mask(mask);
            self.search(cx);
        }
    }

    /// Searches for the field's text on the tab. The rows before stay until the first results.
    fn search(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        (self.search, self.symbols, self.scan) = (None, None, None);
        (self.searching, self.fresh) = (false, false);
        let query = self.query(cx);
        self.in_progress = !query.is_empty();
        if query.is_empty() {
            self.completed = true;
            self.set_loading_row(false, cx);
            self.set_rows(Vec::new(), String::new(), cx);
            return;
        }
        self.completed = false;
        self.searching = true;
        let tab = self.tab_id();
        let (scope, everywhere) = (self.filters[self.selected].scope, self.filters[self.selected].everywhere());
        let (find_files, find_text) = (self.searches(FILES), self.searches(TEXT));
        let found_actions = if self.searches(ACTIONS) {
            // "Include non-project items" shows disabled actions too, on All.
            actions::search(&query, everywhere, cx)
        } else {
            Vec::new()
        };
        let root = self.source.root().to_owned();
        let listing = (find_files || find_text).then(|| self.listing(scope, cx));
        self.model.set_query(query.clone());
        let job = find_text
            .then(|| {
                // `SeTextItemsProvider.createSearchModel`: All searches for the plain text.
                let model = if tab == ALL { self.model.plain() } else { self.model.clone() };
                self.source.text_job(&model, scope)
            })
            .flatten();
        let symbols = self.ask_for_symbols(&query, scope, cx);
        let (cancel, text_cancel) = (self.cancel.clone(), self.cancel.clone());
        let pattern = query.clone();
        let hidden = self.hidden.file_types.clone();
        let found = cx.background_spawn(async move {
            let listed: Arc<Listed> = match listing {
                Some(listing) => listing.await,
                None => Default::default(),
            };
            let mut files = if find_files { files::search(&pattern, &root, &listed, &cancel) } else { Vec::new() };
            files::leave_out(&mut files, &hidden);
            (files, listed)
        });
        self.search = Some(cx.spawn(async move |this, cx| {
            let (files, listed) = found.await;
            let mut rows: Vec<Row> = files.into_iter().map(Row::File).collect();
            rows.extend(found_actions.into_iter().map(Row::Action));
            if let Some(symbols) = symbols {
                // On All, what is there shows without them.
                let wait = if tab == ALL { SYMBOLS_WAIT } else { std::time::Duration::MAX };
                let executor = cx.background_executor().clone();
                let wait = async {
                    match wait {
                        std::time::Duration::MAX => std::future::pending().await,
                        wait => executor.timer(wait).await,
                    }
                };
                match futures::future::select(symbols, std::pin::pin!(wait)).await {
                    futures::future::Either::Left((found, _)) => rows.extend(found.into_iter().map(Row::Symbol)),
                    futures::future::Either::Right((_, symbols)) => {
                        let query = query.clone();
                        this.update(cx, |this, cx| {
                            this.symbols = Some(cx.spawn(async move |this, cx| {
                                let found = symbols.await;
                                this.update(cx, |this, cx| this.add_symbols(found, query, cx)).ok();
                            }));
                        })
                        .ok();
                    }
                }
            }
            rows.sort_by_key(Row::order);
            // Text, which weighs nothing, comes after the others, which don't wait for it.
            let early = job.is_some() && !rows.is_empty();
            if early {
                let (rows, query) = (std::mem::take(&mut rows), query.clone());
                this.update(cx, |this, cx| {
                    this.set_loading_row(true, cx);
                    this.set_rows(rows, query, cx);
                })
                .ok();
            }
            let text = cx.background_spawn(async move {
                let mut scan = job.map(|job| job.start(&listed.files));
                let text = scan.as_mut().map(|scan| scan.page(TEXT_PAGE, &[], &text_cancel));
                (text.unwrap_or_default(), scan)
            });
            let (text, scan) = text.await;
            this.update(cx, |this, cx| {
                this.searching = false;
                // Symbols may have come before it.
                if early || this.fresh {
                    this.in_progress = false;
                    this.add_text(text, scan, cx);
                } else {
                    rows.extend(text.into_iter().map(Row::Text));
                    this.found(rows, query, scan, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// More lines of text after the results, and where the search goes on.
    fn add_text(&mut self, hits: Vec<crate::find_files::Hit>, scan: Option<TextScan>, cx: &mut Context<Self>) {
        let count = hits.len();
        self.results.borrow_mut().rows.extend(hits.into_iter().map(Row::Text));
        self.scan = scan.filter(|scan| !scan.exhausted());
        self.update_completed(cx);
        self.table.update(cx, |table, cx| {
            table.append_rows(count, cx);
            table.report_view(cx);
        });
        cx.notify();
    }

    /// Whether there is more to come, which the loading row says.
    fn update_completed(&mut self, cx: &mut Context<Self>) {
        self.completed = !self.searching && self.symbols.is_none() && self.scan.is_none();
        self.set_loading_row(!self.completed, cx);
    }

    /// Asks the language servers for the classes and symbols the tab shows, those in its scope.
    fn ask_for_symbols(&mut self, query: &str, scope: usize, cx: &mut Context<Self>) -> Option<Task<Vec<SymbolItem>>> {
        let (classes, symbols) = (self.searches(CLASSES), self.searches(SYMBOLS));
        let pattern = symbols::Pattern::new(query).filter(|_| classes || symbols)?;
        let servers = self.servers.upgrade()?;
        let (name, libraries) = (pattern.query(), scope == ALL_PLACES);
        let ask =
            |only_types| servers.read(cx).clients().filter_map(|client| client.symbols(&name, only_types, libraries)).collect::<Vec<_>>();
        let asked_classes = if classes { ask(true) } else { Vec::new() };
        let asked_symbols = if symbols { ask(false) } else { Vec::new() };
        if asked_classes.is_empty() && asked_symbols.is_empty() {
            return None;
        }
        let listing = (!libraries).then(|| self.listing(scope, cx));
        let hidden = self.hidden.languages.clone();
        Some(cx.background_spawn(async move {
            let (classes, symbols) = futures::join!(futures::future::join_all(asked_classes), futures::future::join_all(asked_symbols));
            let mut found = pattern.matching(classes.concat(), symbols.concat());
            if let Some(listing) = listing {
                symbols::keep_listed(&mut found, &listing.await.files);
            }
            found.retain(|item| !hidden.contains(crate::file_type::of_file(&item.symbol.path).name));
            found
        }))
    }

    /// Puts symbols that came after the other results in their places among them; what is selected stays so,
    /// but for the first row, which nobody may have chosen.
    fn add_symbols(&mut self, found: Vec<SymbolItem>, query: String, cx: &mut Context<Self>) {
        self.symbols = None;
        let found = found.into_iter().map(Row::Symbol);
        if !self.fresh {
            let rows: Vec<Row> = found.collect();
            if !rows.is_empty() {
                self.in_progress = false;
                self.set_rows(rows, query, cx);
            } else if !self.searching {
                return self.found(rows, query, None, cx);
            }
            return self.update_completed(cx);
        }
        if found.len() > 0 {
            let lead = self.table.read(cx).selection().lead().filter(|lead| *lead > 0);
            let mut rows: Vec<_> = std::mem::take(&mut self.results.borrow_mut().rows).into_iter().enumerate().collect();
            rows.extend(found.map(|row| (usize::MAX, row)));
            rows.sort_by_key(|(_, row)| row.order());
            let selected = lead.and_then(|lead| rows.iter().position(|(index, _)| *index == lead)).unwrap_or(0);
            let count = rows.len();
            self.results.borrow_mut().rows = rows.into_iter().map(|(_, row)| row).collect();
            self.table.update(cx, |table, cx| {
                table.set_row_count(count, cx);
                table.select(Some(selected), cx);
                table.report_view(cx);
            });
        }
        self.update_completed(cx);
        cx.notify();
    }

    /// The first results are there, or none are: then the tab looks everywhere, once
    /// (`autoToggle`).
    fn found(&mut self, rows: Vec<Row>, query: String, scan: Option<TextScan>, cx: &mut Context<Self>) {
        if rows.is_empty() && self.symbols.is_some() {
            // They say whether anything is found.
            return;
        }
        let filter = self.filter();
        if rows.is_empty() && filter.auto_toggle && filter.scope == PROJECT_FILES {
            filter.scope = ALL_PLACES;
            filter.last_not_found = Some(query.clone());
            // IntelliJ leaves the rows before until the wider search ends, which its indexes make
            // short. Without them it can take long, and those rows don't match.
            self.set_rows(Vec::new(), query, cx);
            return self.search(cx);
        }
        self.in_progress = false;
        self.scan = scan.filter(|scan| !scan.exhausted());
        self.update_completed(cx);
        self.set_rows(rows, query, cx);
    }

    /// New rows in place of the old, the first selected (`autoSelectIndex`).
    fn set_rows(&mut self, rows: Vec<Row>, query: String, cx: &mut Context<Self>) {
        let count = rows.len();
        self.fresh = true;
        *self.results.borrow_mut() = Results { rows, query };
        self.table.update(cx, |table, cx| {
            table.set_row_count(count, cx);
            if count > 0 {
                table.select_towards(0, -1, cx);
            }
            table.report_view(cx);
        });
        self.update_info(cx);
        self.update_preview(cx);
        self.update_documentation(cx);
        cx.notify();
    }

    /// The loading row (`SeResultListMoreRow`) after the others while there is more to find.
    fn set_loading_row(&mut self, visible: bool, cx: &mut Context<Self>) {
        let icon = self.loading_icon.clone();
        let inset = rows::content_inset(cx);
        let height = f32::from(jolt_ui::current_theme::list::row_height(cx.theme()));
        let footer: Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyElement> =
            Rc::new(move |_, _| div().size_full().pl(px(inset)).flex().items_center().child(icon.clone()).into_any_element());
        self.table.update(cx, |table, cx| table.set_footer(visible.then_some((height, footer)), cx));
    }

    /// Loads more text when the view comes near the rows' end.
    fn view_changed(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_none() {
            return;
        }
        let (range, _) = self.table.read(cx).view(cx);
        let rest = f32::from(range.content - range.viewport - range.offset);
        if rest >= (f32::from(range.viewport) / 2.).max(LOAD_MORE_REST) {
            return;
        }
        let Some(mut scan) = self.scan.take() else { return };
        let cancel = self.cancel.clone();
        let shown: Vec<_> = self
            .results
            .borrow()
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Text(hit) => Some(hit.clone()),
                _ => None,
            })
            .collect();
        let page = cx.background_spawn(async move {
            let hits = scan.page(TEXT_PAGE, &shown, &cancel);
            (hits, scan)
        });
        self.search = Some(cx.spawn(async move |this, cx| {
            let (hits, scan) = page.await;
            this.update(cx, |this, cx| this.add_text(hits, Some(scan), cx)).ok();
        }));
    }

    /// Several results stay selected only where each can be opened with others
    /// (`supportsMultiSelection`), which text can't.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let (count, lead) = {
            let selection = self.table.read(cx).selection();
            (selection.len(), selection.lead())
        };
        let has_text = {
            let results = self.results.borrow();
            self.table.read(cx).selection().rows().any(|row| matches!(results.rows.get(row), Some(Row::Text(_))))
        };
        if count > 1 && has_text {
            self.table.update(cx, |table, cx| table.select(lead, cx));
        }
        self.update_info(cx);
        self.update_preview(cx);
        self.update_documentation(cx);
        cx.notify();
    }

    fn selected_row(&self, cx: &App) -> Option<Row> {
        let lead = self.table.read(cx).selection().lead()?;
        self.results.borrow().rows.get(lead).cloned()
    }

    /// `ShowQuickDocInfoAction`: the selected result's documentation beside the popup, or the focus for it.
    fn show_documentation(&mut self, cx: &mut Context<Self>) {
        let Some(own) = self.window else { return };
        let request = self.selected_row(cx).and_then(|row| self.documentation_request(row, cx));
        let this = cx.weak_entity();
        let documentation = self.documentation.get_or_insert_with(|| {
            // The focus went from the documentation to neither of the two.
            let left = move |cx: &mut App| {
                let close = |_, window: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.close(window, cx)).ok();
                own.update(cx, close).ok();
            };
            cx.new(|_| SearchDocumentation::new(self.source.root().to_owned(), own, Rc::new(left)))
        });
        documentation.update(cx, |documentation, cx| documentation.show(request, cx));
    }

    /// `updateQuickDocPopup`.
    fn update_documentation(&mut self, cx: &mut Context<Self>) {
        let Some(documentation) = self.documentation.clone().filter(|documentation| documentation.read(cx).is_open(cx)) else { return };
        let nothing = || Request { documentation: Task::ready(None), source: None };
        let request = self.selected_row(cx).map(|row| self.documentation_request(row, cx).unwrap_or_else(nothing));
        documentation.update(cx, |documentation, cx| documentation.select(request, cx));
    }

    fn close_documentation(&mut self, cx: &mut Context<Self>) -> bool {
        self.documentation.clone().is_some_and(|documentation| documentation.update(cx, |documentation, cx| documentation.close(cx)))
    }

    /// What tells about a result: a file for itself and the text in it, a language server for a symbol. An action has nothing.
    fn documentation_request(&self, row: Row, cx: &mut Context<Self>) -> Option<Request> {
        let of_file = |path: &std::path::Path, cx: &mut App| crate::file_documentation::of(path, self.source.root(), cx);
        let documentation = match &row {
            Row::File(file) => of_file(&file.path, cx),
            Row::Text(hit) => of_file(&hit.path, cx),
            Row::Symbol(SymbolItem { symbol, .. }) => {
                let (symbol, buffers, servers) = (symbol.clone(), self.source.buffers(), self.servers.clone());
                cx.spawn(async move |_, cx| {
                    let path = symbol.path.clone();
                    let place = cx.background_spawn(async move {
                        let range = symbol.range?;
                        let document = crate::find_files::load(&symbol.path, &buffers);
                        Some(document.and_then(|document| symbols::name_place(&symbol, document.rope())).unwrap_or(range.start))
                    });
                    let place = place.await?;
                    servers.update(cx, |servers, cx| servers.documentation_at(&path, place, cx)).ok()?.await
                })
            }
            Row::Action(_) => return None,
        };
        let (this, own) = (cx.weak_entity(), self.window?);
        let source = move |_: &mut Window, cx: &mut App| {
            let (this, row) = (this.clone(), row.clone());
            cx.defer(move |cx| {
                let open = |_, window: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.open(vec![row], false, window, cx)).ok();
                own.update(cx, open).ok();
            });
        };
        Some(Request { documentation, source: Some(Rc::new(source)) })
    }

    /// Whether the tab previews its results (`isPreviewEnabled`) and the user wants that.
    fn previews(&self, cx: &App) -> bool {
        self.tab_id() != ACTIONS && SearchEverywherePreview::get(cx)
    }

    /// `fetchPreview`: the first selected result (`getSelectedValue`) in the preview; a file is
    /// a usage of all of it (`SearchEverywherePreviewFetcher`).
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        if !self.previews(cx) {
            return;
        }
        self.placing = None;
        let buffers = self.source.buffers();
        let previewed = {
            let results = self.results.borrow();
            let row = self.table.read(cx).selection().rows().next().and_then(|row| results.rows.get(row));
            match row {
                None => Previewed::Nothing,
                Some(Row::File(file)) if file.folder => Previewed::Unavailable,
                Some(Row::File(file)) => Previewed::new([(Arc::new(file.path.clone()), WHOLE_FILE)]),
                Some(Row::Symbol(SymbolItem { symbol, .. })) => {
                    let (path, range) = (Arc::new(symbol.path.clone()), symbol.range.unwrap_or_default());
                    self.placing = Some(cx.spawn(async move |this, cx| {
                        let (of, open) = (path.clone(), buffers.clone());
                        let place = cx.background_spawn(async move {
                            let document = crate::find_files::load(&of, &open)?;
                            jolt_lsp::to_range(document.rope(), range)
                        });
                        let place = place.await.map_or(WHOLE_FILE, |place| (place.start, place.end));
                        this.update(cx, |this, cx| {
                            this.preview.update(cx, |preview, cx| preview.show(Previewed::new([(path, place)]), buffers, cx));
                        })
                        .ok();
                    }));
                    return;
                }
                Some(Row::Text(hit)) => Previewed::new(hit.matches().map(|range| (hit.path.clone(), range))),
                Some(Row::Action(_)) => Previewed::Unavailable,
            }
        };
        self.preview.update(cx, |preview, cx| preview.show(previewed, buffers, cx));
    }

    /// `PreviewAction.setSelected`.
    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        let on = !SearchEverywherePreview::get(cx);
        cx.set_global(SearchEverywherePreview(on));
        jolt_settings::save(cx);
        self.update_preview(cx);
        cx.notify();
    }

    fn update_info(&mut self, cx: &App) {
        // With nothing selected the info of the last result stays.
        let results = self.results.borrow();
        let row = self.table.read(cx).selection().lead().and_then(|row| results.rows.get(row));
        let info = row.map(|row| match row {
            Row::File(file) => Info { text: rows::user_home_relative(&file.path), action: false },
            Row::Symbol(item) => Info { text: rows::user_home_relative(&item.symbol.path), action: false },
            Row::Text(hit) => Info { text: rows::user_home_relative(&hit.path), action: false },
            Row::Action(action) => Info { text: action.description.as_deref().unwrap_or_default().to_owned(), action: true },
        });
        drop(results);
        if info.is_some() {
            self.info = info;
        }
    }

    /// The popup is expanded while there is a pattern (`isCompactViewMode`).
    fn expanded(&self, cx: &App) -> bool {
        !self.query(cx).is_empty()
    }

    fn choose(&self, choice: Choice, cx: &mut App) {
        // The chosen thing happens in the window the popup belongs to.
        let on_choice = self.on_choice.clone();
        cx.defer(move |cx| on_choice(choice, cx));
    }

    /// Closes the popup, keeping its text and options (`saveSearchText`).
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.close_filter(cx);
        self.close_documentation(cx);
        let query = self.query(cx);
        history::save(self.source.root(), &query, self.tab_id(), cx);
        self.choose(Choice::Options(self.model.clone()), cx);
        self.store_place(window, cx);
        window.remove_window();
    }

    /// `AbstractPopup.cancel` and the popup's disposer: remembers where the popup is, and its size
    /// expanded, if it has been that or was resized.
    fn store_place(&self, window: &Window, cx: &mut Context<Self>) {
        let bounds = window.bounds();
        let expanded = self.shown.as_ref().filter(|shown| !shown.compact).map(|shown| shown.size.size());
        let size = expanded.or(self.extended_size).map(|size| size.map(px)).unwrap_or_default();
        let place = gpui::Bounds::new(bounds.origin, size);
        let Some(display) = window.display(cx).or_else(|| cx.primary_display()) else { return };
        let (root, frame) = (self.source.root().to_owned(), self.frame);
        cx.defer(move |cx| {
            frame
                .update(cx, |_, frame, cx| {
                    jolt_settings::window_state::store_bounds(&root, POPUP_LOCATION_KEY, place, display.as_ref(), frame, cx);
                })
                .ok();
        });
    }

    /// `getMinimumSize`.
    fn minimum_size(compact: bool, cx: &App) -> gpui::Size<f32> {
        let height = Self::compact_size(cx).height;
        gpui::size(MIN_WIDTH, if compact { height } else { height + MIN_RESULTS_HEIGHT })
    }

    /// `calcPreferredSize`: the size the user gave the popup, else its most.
    fn preferred_size(&self, compact: bool, cx: &App) -> gpui::Size<f32> {
        let height = if compact {
            Self::compact_size(cx).height
        } else {
            self.extended_size.map_or_else(|| f32::from(jolt_ui::current_theme::big_popup_max_list_height()), |size| size.height)
        };
        gpui::size(self.extended_size.map_or_else(|| self.header_width.get().max(MIN_WIDTH), |size| size.width), height)
    }

    /// `updateViewMode` and `updatePopupWidthIfNecessary`: resizes the popup as it expands or
    /// shrinks back, and for a header that needs more room.
    fn update_size(&mut self, window: &mut Window, cx: &App) {
        let compact = !self.expanded(cx);
        let narrow = self.extended_size.is_none() && f32::from(window.viewport_size().width) < self.header_width.get();
        if self.shown.as_ref().is_some_and(|shown| shown.compact == compact) && !narrow {
            return;
        }
        let size = self.preferred_size(compact, cx).max(&Self::minimum_size(compact, cx));
        let now = window.viewport_size().map(f32::from);
        self.shown = Some(Shown { compact, size: GivenSize::new(size, now) });
        if now != size {
            window.resize(size.map(px));
        }
    }

    /// The popup's resize listener (`createPopup`): the user's size is kept, but a compact popup's
    /// height isn't.
    fn bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(documentation) = self.documentation.clone() {
            documentation.update(cx, |documentation, cx| documentation.place(window, cx));
        }
        let size = window.viewport_size().map(f32::from);
        let Some(shown) = &mut self.shown else { return };
        if !shown.size.is_changed(size) {
            return;
        }
        let height = if shown.compact { self.preferred_size(false, cx).height } else { size.height };
        self.extended_size = Some(gpui::size(size.width, height));
        cx.notify();
    }

    /// `elementsSelected`: opens the selected results; with Shift, or as the info row's link does,
    /// in a split to the right.
    fn open_selected(&mut self, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selected: Vec<Row> = {
            let results = self.results.borrow();
            self.table.read(cx).selection().rows().filter_map(|row| results.rows.get(row).cloned()).collect()
        };
        self.open(selected, split, window, cx);
    }

    fn open(&mut self, selected: Vec<Row>, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        // `GotoActionAction.openOptionOrPerformAction`: a disabled action does nothing.
        if selected.is_empty() || selected.iter().any(|row| matches!(row, Row::Action(action) if !action.enabled)) {
            return;
        }
        // `inplaceChange`: the popup stays open for a toggle.
        if let [Row::Action(ActionItem { id, switch: Some(_), .. })] = selected.as_slice() {
            return self.choose(Choice::Perform(id.clone()), cx);
        }
        let line = files::line_and_column(&self.query(cx));
        self.close(window, cx);
        for row in selected {
            let choice = match row {
                Row::File(file) if file.folder => Choice::Select(file.path),
                Row::File(file) => {
                    Choice::Open { path: file.path, place: line.map_or(Place::AsItWas, |(line, column)| Place::Line(line, column)), split }
                }
                Row::Symbol(SymbolItem { symbol, .. }) => {
                    let place = symbol.range.map_or(Place::AsItWas, |range| Place::Position(range.start));
                    Choice::Open { path: symbol.path, place, split }
                }
                Row::Text(hit) => Choice::Open { path: hit.path.to_path_buf(), place: Place::Offset(hit.start), split },
                Row::Action(action) => Choice::Perform(action.id),
            };
            self.choose(choice, cx);
        }
    }

    /// `SeAssignShortcutAction`, for the selected action: its dialog, which is modal, closes the popup.
    fn assign_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.table.read(cx).selection().rows().next();
        let row = row.and_then(|row| self.results.borrow().rows.get(row).cloned());
        if let Some(Row::Action(action)) = row {
            self.close(window, cx);
            self.choose(Choice::AssignShortcut(action.id), cx);
        }
    }

    fn find_in_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.close(window, cx);
        self.choose(Choice::FindInFiles(query), cx);
    }

    /// Whether the tab's search goes through a source: on All, those its filter leaves in.
    fn searches(&self, source: &str) -> bool {
        self.tab_id() == source || (self.tab_id() == ALL && !self.hidden.sources.contains(source))
    }

    /// `openInFindToolWindow`: all the results of the tab's sources that can be shown there, which
    /// actions can't (`canBeShownInFindResults`).
    fn open_in_find_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if self.tab_id() == ACTIONS || query.is_empty() {
            return;
        }
        let scope = self.filters[self.selected].scope;
        let root = self.source.root().to_owned();
        let mut results = TabResults { query, sources: Vec::new(), root: root.clone(), files: None, symbols: Vec::new(), text: None };
        if self.searches(CLASSES) {
            results.sources.push("Classes".into());
        }
        if self.searches(FILES) {
            results.sources.push(ide_message("search.everywhere.group.name.files", cx).into());
            results.files = Some(find_window::FileResults {
                listing: self.listing(scope, cx),
                hidden: self.hidden.file_types.clone(),
                usages: FindRequest::whole_files(root, cx),
            });
        }
        if self.searches(SYMBOLS) {
            results.sources.push(ide_message("search.everywhere.group.name.symbols", cx).into());
        }
        let rows = self.results.borrow();
        let symbols = rows.rows.iter().filter_map(|row| match row {
            Row::Symbol(SymbolItem { symbol, .. }) => Some(jolt_lsp::Target { path: symbol.path.clone(), range: symbol.range? }),
            _ => None,
        });
        results.symbols = symbols.filter(|_| self.fresh).collect();
        drop(rows);
        if self.searches(TEXT) {
            results.sources.push(find_message("search.everywhere.group.name", cx).into());
            self.model.set_query(results.query.clone());
            let model = if self.tab_id() == ALL { self.model.plain() } else { self.model.clone() };
            // Not for an expression that isn't valid.
            results.text = Some(self.source.request(&model, scope)).filter(|request| request.search().is_some());
        }
        self.close(window, cx);
        self.choose(Choice::ShowResults(results), cx);
    }

    /// The scope's files, listed in the background once.
    fn listing(&mut self, scope: usize, cx: &App) -> Listing {
        let list = || {
            let list = self.source.list(scope);
            let root = self.source.root().to_owned();
            // The scopes of single files don't hold their folders.
            let folders = matches!(scope, PROJECT_FILES | ALL_PLACES);
            cx.background_spawn(async move {
                let files = list();
                let listed = if folders { Listed::with_folders(files, &root) } else { Listed { files, ..Default::default() } };
                Arc::new(Listed { project_files: scope == ALL_PLACES, ..listed })
            })
            .shared()
        };
        self.lists.entry(scope).or_insert_with(list).clone()
    }

    fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.selected {
            // The button its popup belongs to goes with the tab's toolbar.
            self.close_filter(cx);
            self.selected = index;
            self.history = HistoryIterator::new(self.source.root(), self.tab_id(), cx);
            self.update_preview(cx);
            self.search(cx);
        }
    }

    /// Asked for again while it shows (`SearchEverywhereManager.show`): the same tab looks
    /// everywhere or in the project only, another is switched to.
    fn show_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.tabs.iter().position(|tab| tab.id == id) {
            Some(index) if index == self.selected => self.toggle_everywhere(cx),
            Some(index) => self.select_tab(index, cx),
            None => {}
        }
    }

    /// A scope of the user's choice, which nothing found doesn't widen.
    fn set_scope(&mut self, scope: usize, cx: &mut Context<Self>) {
        *self.filter() = TabFilter { scope, auto_toggle: false, last_not_found: None };
        self.search(cx);
    }

    /// `onProjectScopeToggled`: everywhere, or the project alone.
    fn toggle_everywhere(&mut self, cx: &mut Context<Self>) {
        let scope = if self.filters[self.selected].everywhere() { PROJECT_FILES } else { ALL_PLACES };
        self.set_scope(scope, cx);
    }

    /// `autoToggle` aside, whether the tab offers to look everywhere (`canToggleEverywhere`).
    fn can_widen(&self) -> bool {
        self.filters[self.selected].scope == PROJECT_FILES
    }

    fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.set_text(text, cx);
            field.select_all(cx);
        });
        self.text_changed(cx);
    }

    fn toggle_option(&mut self, option: FindOption, cx: &mut Context<Self>) {
        let on = match option {
            FindOption::Case => &mut self.model.options.case_sensitive,
            FindOption::Words => &mut self.model.options.whole_words,
            FindOption::Regex => &mut self.model.options.regex,
        };
        *on = !*on;
        self.search(cx);
    }

    /// "Clear all options" of the Text tab's empty text.
    fn clear_options(&mut self, cx: &mut Context<Self>) {
        self.model.options.case_sensitive = false;
        self.model.options.whole_words = false;
        self.model.options.regex = false;
        self.model.set_file_mask(None);
        if let Some(editor) = self.mask.read(cx).editor().cloned() {
            let text = mask_text(cx);
            editor.update(cx, |editor, cx| editor.set_text(&text, cx));
        }
        self.search(cx);
    }

    fn move_selection(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let count = self.results.borrow().rows.len();
        if count == 0 {
            return;
        }
        let completed = self.completed;
        self.table.update(cx, |table, cx| {
            if extend {
                table.perform_action(if down { "selectNextRowExtendSelection" } else { "selectPreviousRowExtendSelection" }, cx);
            } else if down {
                table.move_cyclic(true, cx);
            } else {
                match table.selection().lead().unwrap_or(0) {
                    // The last row isn't known yet.
                    0 if !completed => {}
                    0 => table.select_towards(count - 1, 1, cx),
                    row => table.select_towards(row - 1, -1, cx),
                }
            }
        });
    }

    /// `scrollList`: about a page down, or to the first row.
    fn scroll_list(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.results.borrow().rows.len();
        if count == 0 {
            return;
        }
        self.table.update(cx, |table, cx| {
            if down {
                let shift = table.visible_row_count(cx).saturating_sub(PAGE_OVERLAP).max(1);
                let row = (table.selection().lead().unwrap_or(0) + shift).min(count - 1);
                table.select_towards(row, 1, cx);
            } else {
                table.select_towards(0, -1, cx);
            }
        });
    }

    /// The popup's shortcuts. Returns whether `stroke` is one.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.popup.is_open() || self.mask.read(cx).is_open() {
            return false;
        }
        let in_mask = self.mask.read(cx).editor().is_some_and(|editor| editor.read(cx).is_focused(window));
        let modifiers = stroke.modifiers;
        let plain = !modifiers.modified();
        let shift = modifiers.shift && modifiers.number_of_modifiers() == 1;
        let alt = modifiers.alt && modifiers.number_of_modifiers() == 1;
        let matches = |id: &str, cx: &App| ActionKeystrokes::matches(id, stroke, cx);
        let count = self.tabs.len();
        let next = (self.selected + 1) % count;
        let previous = (self.selected + count - 1) % count;
        match stroke.key.as_str() {
            // `StackingPopupDispatcher`: the popup shown last closes.
            _ if self.info.as_ref().is_some_and(|info| info.action) && matches("ShowIntentionActions", cx) => {
                self.assign_shortcut(window, cx);
            }
            "escape" if plain && self.close_filter(cx) => {}
            "escape" if plain && self.close_documentation(cx) => {}
            "escape" if plain => self.close(window, cx),
            "tab" if plain => self.select_tab(next, cx),
            "tab" if shift => self.select_tab(previous, cx),
            "enter" if !in_mask => self.open_selected(shift, window, cx),
            // Registered on the search field, so not in the preview's editor.
            "down" | "up" if !in_mask && !self.preview.read(cx).is_focused(window, cx) && (plain || shift) => {
                self.move_selection(stroke.key == "down", shift, cx)
            }
            // `SearchTextField.SHOW_HISTORY_SHORTCUT` and `ALT_SHOW_HISTORY_SHORTCUT`.
            "down" if alt => {
                let text = self.history.next();
                self.set_text(&text, cx);
            }
            "up" if alt => {
                let text = self.history.previous();
                self.set_text(&text, cx);
            }
            "pagedown" | "pageup" if plain => self.scroll_list(stroke.key == "pagedown", cx),
            // `ScrollingUtil.installMoveUpAction` and `installMoveDownAction`.
            _ if !in_mask && !self.preview.read(cx).is_focused(window, cx) && matches("EditorDown", cx) => {
                self.move_selection(true, false, cx)
            }
            _ if !in_mask && !self.preview.read(cx).is_focused(window, cx) && matches("EditorUp", cx) => {
                self.move_selection(false, false, cx)
            }
            _ if matches(crate::documentation_popup::ACTION, cx) => self.show_documentation(cx),
            _ if matches("NextTab", cx) => self.select_tab(next, cx),
            _ if matches("PreviousTab", cx) => self.select_tab(previous, cx),
            _ if matches("GotoFile", cx) => self.show_tab(FILES, cx),
            _ if matches("GotoClass", cx) => self.show_tab(CLASSES, cx),
            _ if matches("GotoSymbol", cx) => self.show_tab(SYMBOLS, cx),
            _ if matches("GotoAction", cx) => self.show_tab(ACTIONS, cx),
            _ if matches("TextSearchAction", cx) => self.show_tab(TEXT, cx),
            _ if matches("FindInPath", cx) => self.find_in_files(window, cx),
            key => return self.mnemonic(key, modifiers, window, cx),
        }
        true
    }

    /// The mnemonics: Alt, on macOS with Control too or alone (`MnemonicHelper`).
    fn mnemonic(&mut self, key: &str, modifiers: gpui::Modifiers, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !modifiers.alt || modifiers.shift || modifiers.platform || (modifiers.control && !cfg!(target_os = "macos")) {
            return false;
        }
        match key {
            "c" if self.tab_id() == TEXT => self.toggle_option(FindOption::Case, cx),
            "w" if self.tab_id() == TEXT => self.toggle_option(FindOption::Words, cx),
            "x" if self.tab_id() == TEXT => self.toggle_option(FindOption::Regex, cx),
            // `ScopeChooserAction.TOGGLE` and `CHOOSE`.
            "p" if self.has_scope_chooser() => self.toggle_everywhere(cx),
            "o" if self.has_scope_chooser() => self.choose_scope(window, cx),
            _ => return false,
        }
        true
    }

    /// `ScopeChooserAction.actionPerformed`: the scopes under the button.
    fn choose_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        let mut initial = 0;
        let selected = self.filters[self.selected].scope;
        for (place, (index, name, icon)) in self.source.scopes().enumerate() {
            if index == selected {
                initial = place;
            }
            // `collectScopesAndSeparators` puts the separator above the scope before the one it
            // comes with (see fork-candidates).
            if self.source.local_changes == Some(index) {
                entries.insert(entries.len().saturating_sub(1), ListEntry::Header("Local Changes".into()));
            }
            let mut item = ListItem::new(index.to_string(), name.to_owned());
            item.icon = icon.map(Into::into);
            entries.push(ListEntry::Item(item));
        }
        // `showUnderneathOf`, for an action button.
        let button = self.scope_bounds.get();
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let style = jolt_ui::list_popup::ListStyle {
            max_rows: Some(SCOPE_ROWS),
            initial_index: Some(initial),
            own_icon_room: true,
            speed_search: true,
            ..Default::default()
        };
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Ok(scope) = id.parse() {
                this.set_scope(scope, cx);
            }
        };
        ContextMenu::show_list_styled(self, |this| &mut this.popup, entries, position, style, chosen, window, cx);
    }

    /// `showHistoryPopup`: the tab's searches under the search icon.
    fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.list.is_empty() {
            return;
        }
        let items = self.history.list.iter().map(|text| ListEntry::Item(ListItem::new(text.clone(), text.clone()))).collect();
        // The icon's holder, `scale(2)` under it.
        let holder = jolt_ui::search_field::extension_bounds(FIELD_HEIGHT, &[Extension::search(true)], 0);
        let left = FIELD_WRAPPER_X + jolt_ui::search_field::BORDER_INSET + jolt_ui::search_field::CONTENT_INSET;
        let top = Self::header_height(cx) + FIELD_WRAPPER_Y + jolt_ui::search_field::BORDER_INSET + jolt_ui::search_field::CONTENT_INSET;
        let position = gpui::point(px(left + holder.x), px(top + holder.y + holder.size + 2.));
        let chosen = |this: &mut Self, text: SharedString, _: &mut Window, cx: &mut Context<Self>| this.set_text(&text, cx);
        let style = jolt_ui::list_popup::ListStyle::default();
        ContextMenu::show_list_styled(self, |this| &mut this.popup, items, position, style, chosen, window, cx);
    }

    /// `updateEmptyStatus`: why there are no rows and what else to try.
    fn empty_lines(&self, this: &gpui::WeakEntity<Self>, cx: &App) -> Vec<StatusLine> {
        if !self.completed {
            return Vec::new();
        }
        type Run = fn(&mut SearchEverywhere, &mut Window, &mut Context<SearchEverywhere>);
        let link = |text: String, run: Run| {
            let this = this.clone();
            StatusLine::link(text, move |window, cx| _ = this.update(cx, |this, cx| run(this, window, cx)), cx)
        };
        let nothing = format!("{}.", ide_message("searcheverywhere.nothing.found.for.all.anywhere", cx));
        let set_scope = ide_message("searcheverywhere.try.to.reset.scope", cx);
        let all_places = self.source.scope_name(ALL_PLACES).to_lowercase();
        let widen: Run = |this, _, cx| this.set_scope(ALL_PLACES, cx);
        let mut lines = Vec::new();
        match self.tab_id() {
            TEXT => {
                lines.push(StatusLine::text(nothing, cx));
                let options = self.model.options;
                let used: String = [
                    (options.case_sensitive, "find.popup.case.sensitive.label", ""),
                    (options.whole_words, "find.whole.words.label", " "),
                    (options.regex, "find.regex.label", " "),
                    (self.model.file_mask().is_some(), "find.popup.filemask.label", " "),
                ]
                .into_iter()
                .filter(|(on, ..)| *on)
                .map(|(_, key, gap)| format!("{gap}{}", find_message(key, cx)))
                .collect();
                if !used.is_empty() {
                    lines.push(StatusLine::text(find_message("message.nothingFound.used.options", cx), cx));
                    lines.push(StatusLine::text(used, cx));
                    lines.push(link(find_message("find.popup.clear.all.options", cx), |this, _, cx| this.clear_options(cx)));
                }
                if self.can_widen() {
                    lines.push(link(format!("{set_scope} {all_places}"), widen));
                }
            }
            ALL => {
                lines.push(StatusLine::text(nothing, cx));
                if self.can_widen() {
                    lines.push(StatusLine::text("", cx));
                    lines.push(link(format!("{set_scope} {all_places}"), widen));
                }
            }
            tab => {
                // `getEmptyResultInfo`: what can be tried, two to a line.
                let (widens, filtered, finds) = (self.can_widen(), self.hidden.is_active(tab, cx), tab != ACTIONS);
                let mut line = StatusLine { icon: None, fragments: Vec::new() };
                if widens {
                    line = line.append_text(set_scope, cx);
                    line.fragments.extend(link(format!(" {all_places}"), widen).fragments);
                }
                if filtered {
                    let mut reset = ide_message("searcheverywhere.reset.filters", cx);
                    if widens {
                        line = line.append_text(", ", cx);
                        reset = reset.to_lowercase();
                    }
                    line.fragments.extend(link(reset, |this, _, cx| this.set_hidden(Default::default(), cx)).fragments);
                }
                let mut printed = widens as u32 + filtered as u32;
                if printed >= 2 {
                    lines.push(std::mem::replace(&mut line, StatusLine { icon: None, fragments: Vec::new() }));
                    printed = 0;
                }
                // `canBeShownInFindResults`: not for actions.
                if finds {
                    let using = if widens || filtered {
                        format!(" {} ", ide_message("searcheverywhere.use.optional", cx))
                    } else {
                        format!("{} ", ide_message("searcheverywhere.use.main", cx))
                    };
                    line = line.append_text(using, cx);
                    let find = link(ide_message("searcheverywhere.try.to.find.in.files", cx), Self::find_in_files);
                    line.fragments.extend(find.fragments);
                    if let Some(shortcut) = ActionShortcuts::text("FindInPath", cx) {
                        line = line.append_text(format!(" ({shortcut})"), cx);
                    }
                    if printed + 1 >= 2 {
                        lines.push(std::mem::replace(&mut line, StatusLine { icon: None, fragments: Vec::new() }));
                    }
                    line = line.append_text(format!(" {}", ide_message("searcheverywhere.to.perform.fulltext.search", cx)), cx);
                }
                if widens || filtered || finds {
                    lines.push(line.append_text(".", cx));
                }
            }
        }
        lines
    }

    /// `SePopupHeaderPane.tabbedPane`: a header in the regular font, which doesn't take the focus.
    fn tabbed_pane(&self, cx: &App) -> TabbedPane {
        let tabs = self.tabs.iter().map(|tab| tabbed_pane::Tab::new(tab.name.clone())).collect();
        TabbedPane::new("se-tabs", tabs, self.selected).header().font_size(cx.theme().ui_font_size).focusable(false)
    }

    fn tab_id(&self) -> &'static str {
        self.tabs[self.selected].id
    }

    /// The tabs of targets (files, classes, symbols) and text filter by scope.
    fn has_scope_chooser(&self) -> bool {
        !matches!(self.tab_id(), ALL | ACTIONS)
    }

    /// The header's height (`SePopupHeaderPane`): the tabs' height in the header's insets
    /// (`SearchEverywhere.Header.insets`) and the line under it.
    fn header_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let insets = theme.insets("SearchEverywhere.Header.insets", jolt_ui::Insets::new(2, 4, 0, 9));
        f32::from(insets.top) + TabbedPane::header_height(cx) + f32::from(insets.bottom) + 1.
    }

    /// The search row's height: the field in `SearchFieldWithExtension`'s border and the wrapper's.
    fn field_row_height() -> f32 {
        FIELD_HEIGHT + 2. * (jolt_ui::search_field::CONTENT_INSET + jolt_ui::search_field::BORDER_INSET) + 2. * FIELD_WRAPPER_Y
    }

    /// `calcPreferredSize` in the compact mode: at least the least width, as tall as the header,
    /// the search field and the collapsed splitter's line.
    pub fn compact_size(cx: &App) -> gpui::Size<f32> {
        gpui::size(MIN_WIDTH, Self::header_height(cx) + Self::field_row_height() + 1.)
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let insets = theme.insets("SearchEverywhere.Header.insets", jolt_ui::Insets::new(2, 4, 0, 9));
        let tab_height = TabbedPane::header_height(cx);
        let tabs = self.tabbed_pane(cx);
        let x = f32::from(insets.left) + tabs.width(window, cx);
        let this = cx.weak_entity();
        let tabs = tabs.on_select(move |index, _, cx| _ = this.update(cx, |this, cx| this.select_tab(index, cx)));
        let tabs = div()
            .absolute()
            .left(insets.left)
            .top(insets.top)
            // The rest of the header moves the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tabs);
        // The tab's filter toolbar (`getHeaderActions`, `BigPopup.headerToolbarInsets`), against the
        // header's right inset, or after the tabs where that doesn't leave it room.
        let toolbar = theme.insets("SearchEverywhere.Header.toolbarInsets", jolt_ui::Insets::new(2, 18, 2, 9));
        let border = theme.color_or("Separator.separatorColor", 0x393B40);
        let background = theme.color_chain(&["ComplexPopup.Header.background", "Popup.background"], 0x2B2D30);
        let button_height = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let tab = self.tab_id();
        let everywhere = self.filters[self.selected].everywhere();
        let mut width = 0.;
        let mut controls: Vec<gpui::AnyElement> = Vec::new();
        if self.has_scope_chooser() {
            // `ScopeChooserAction.update`: the scope's name cut to 30 (`StringUtil.trimMiddle`),
            // the first P or O in it its mnemonic.
            let scope = self.source.scope_name(self.filters[self.selected].scope);
            let text = jolt_ui::strings::shorten_text_with_ellipsis(scope, 30, 15);
            let mnemonic = text.find(['p', 'P', 'o', 'O']);
            let bounds = self.scope_bounds.clone();
            let button = ActionButtonWithText::new("se-scope", text)
                .arrow()
                .when_some(mnemonic, |button, index| button.mnemonic(index))
                .description(scope_description(cx))
                .on_click(cx.listener(|this, _, window, cx| this.choose_scope(window, cx)));
            width += button.preferred_size(window, cx).0;
            let track = gpui::canvas(move |own, _, _| bounds.set(own), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
            controls.push(div().relative().child(button).child(track).into_any_element());
        } else {
            // `CheckBoxAction`s: "Include non-project items" and "Include disabled actions".
            let (bundle, key) = if tab == ACTIONS {
                ("messages.IdeBundle", "checkbox.disabled.included")
            } else {
                ("messages.ProjectConceptBundle", "checkbox.include.non.project.items")
            };
            let label = crate::main_menu::control_text(bundle, key, &[], cx);
            let room = jolt_ui::action_toolbar::check_box_size(&label, window, cx);
            width += room.width;
            let this = cx.weak_entity();
            let check = CheckBox::new("se-everywhere", label, everywhere)
                .unfocusable()
                .on_toggle(move |_, _, cx| _ = this.update(cx, |this, cx| this.toggle_everywhere(cx)));
            controls.push(jolt_ui::action_toolbar::in_toolbar(room, check));
        }
        if tab == TEXT {
            width += MASK_WIDTH;
            // The combo box is taller than the buttons, all centered in the toolbar.
            let combo_y = (button_height - MASK_HEIGHT) / 2.;
            controls.push(
                div().relative().w(px(MASK_WIDTH)).child(div().absolute().top(px(combo_y)).child(self.mask.clone())).into_any_element(),
            );
        }
        let mut button = |button: ActionButton, bounds: Option<Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>>| {
            width += jolt_ui::action_toolbar::BUTTON_WIDTH;
            let track = bounds
                .map(|bounds| gpui::canvas(move |own, _, _| bounds.set(own), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            controls.push(div().relative().child(button).children(track).into_any_element());
        };
        // `PreviewAction`, `SearchEverywhereFiltersAction` (`ShowFilterAction`) and
        // `ShowInFindToolWindowAction`.
        if tab != ACTIONS {
            button(
                ActionButton::new("se-preview", "expui/general/previewHorizontally.svg")
                    .pushed(
                        SearchEverywherePreview::get(cx),
                        jolt_ui::current_theme::action_button::pressed_background(theme),
                        gpui::transparent_black(),
                    )
                    .help(HelpTooltip::new(ide_message("search.everywhere.preview.action.text", cx)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
                None,
            );
        }
        if !matches!(tab, ACTIONS | TEXT) {
            let filter = ActionButton::new("se-filter", "expui/general/filter.svg")
                .live(self.hidden.is_active(tab, cx), cx)
                .pushed(
                    self.filter_popup.is_some(),
                    jolt_ui::current_theme::action_button::pressed_background(theme),
                    gpui::transparent_black(),
                )
                .help(HelpTooltip::new(ide_message("action.ToggleAction.show.filter.text.filter", cx)));
            let bounds = self.filter_bounds.clone();
            let click = cx.listener(|this, _, window, cx| this.show_filter(this.filter_bounds.get(), window, cx));
            button(filter.on_click(click), Some(bounds));
        }
        let find = ActionButton::new("se-find", "expui/general/openInToolWindow.svg")
            .help(HelpTooltip::new(ide_message("show.in.find.window.button.name", cx)));
        let find = match tab {
            ACTIONS => find.disabled(true),
            _ => find.on_click(cx.listener(|this, _, window, cx| this.open_in_find_window(window, cx))),
        };
        button(find, None);
        let toolbar_width = f32::from(toolbar.left) + width + f32::from(toolbar.right);
        let toolbar_height = f32::from(toolbar.top) + button_height + f32::from(toolbar.bottom);
        self.header_width.set((x + toolbar_width + f32::from(insets.right)).ceil());
        let toolbar_x = (f32::from(window.viewport_size().width) - f32::from(insets.right) - toolbar_width).max(x);
        let toolbar_y = f32::from(insets.top) + ((tab_height - toolbar_height) / 2.).floor();
        let mouse = self.mouse.clone();
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(Self::header_height(cx)))
            .bg(background)
            .border_b_1()
            // `CustomFrameDecorations.separatorForeground`: `JBUI.CurrentTheme.Separator.color`.
            .border_color(border)
            // `WindowMoveListener` on the header.
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                window.prevent_default();
                mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx));
            })
            .child(tabs)
            .child(
                div()
                    .absolute()
                    .left(px(toolbar_x + f32::from(toolbar.left)))
                    .top(px(toolbar_y + f32::from(toolbar.top)))
                    .flex()
                    .h(px(button_height))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(controls),
            )
    }

    fn render_field(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let background = theme.color_or("Popup.background", 0x2B2D30);
        // `addHistoryExtensionToTextField`: the search icon with its history arrow before the text.
        let this = cx.weak_entity();
        let mut search = Extension::search(true);
        search.on_click = Some(Rc::new(move |window, cx| _ = this.update(cx, |this, cx| this.show_history(window, cx))));
        let mut extensions = vec![search];
        match self.tab_id() {
            // `HintHelper`: "Type / to see commands" as a text icon after the text, in
            // `BigPopup.searchFieldGrayForeground`, 3 in from its top and left; laid out first, at
            // the right end. Only a tab with commands shows it (`isCommandsSupported`).
            ALL => {
                let hint = jolt_ui::text_icon::TextIcon::new(
                    "Type / to see commands",
                    theme.ui_font_size,
                    theme.color_or("SearchEverywhere.SearchField.infoForeground", 0x868A91),
                    gpui::transparent_black(),
                )
                .insets_sides(HINT_INSET, HINT_INSET, 0., 0.);
                let size = hint.icon_size(window, cx);
                extensions.insert(0, Extension::text(hint, size));
            }
            // `SeTextFilterEditor.getSearchFieldActions`, the last at the right end.
            TEXT => {
                let options = self.model.options;
                let toggles = [
                    (FindOption::Regex, options.regex, "expui/inline/regex.svg", "find.regex"),
                    (FindOption::Words, options.whole_words, "expui/inline/exactWords.svg", "find.whole.words"),
                    (FindOption::Case, options.case_sensitive, "expui/inline/matchCase.svg", "find.popup.case.sensitive"),
                ];
                for (option, on, icon, key) in toggles {
                    let this = cx.weak_entity();
                    let click = move |_: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.toggle_option(option, cx));
                    extensions.push(Extension::toggle(
                        icon,
                        on,
                        jolt_ui::search_text_area::option_tooltip(key, Some(&self.field_place), cx),
                        click,
                    ));
                }
            }
            _ => {}
        }
        if self.in_progress {
            extensions.push(Extension::view(self.progress_icon.clone()));
        }
        let place = self.field_place.clone();
        let place = gpui::canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let field = SearchFieldWithExtension::new("")
            .editor(self.field.clone())
            .background(background)
            .field_height(FIELD_HEIGHT)
            .extensions(extensions);
        div()
            .flex_none()
            .w_full()
            .h(px(Self::field_row_height()))
            .px(px(FIELD_WRAPPER_X))
            .py(px(FIELD_WRAPPER_Y))
            .bg(background)
            .child(div().relative().size_full().child(field).child(place))
    }

    /// `ExtendedInfoComponent`: what the selected result is, and what else can be done with it.
    fn render_info(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let info = self.info.clone().unwrap_or_default();
        let help_color = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91);
        let shown = self.info.is_some();
        let right = shown.then(|| {
            let shortcut = info.action.then(|| ActionShortcuts::text("ShowIntentionActions", cx)).flatten();
            let link = if info.action {
                let link = jolt_ui::link_label::LinkLabel::new("se-assign", message("messages.LangBundle", "label.assign.shortcut", cx));
                link.on_click(cx.listener(|this, _, window, cx| this.assign_shortcut(window, cx))).into_any_element()
            } else {
                let text = message("messages.LangBundle", "search.everywhere.advertiser.class.on.in.split", cx);
                jolt_ui::link_label::LinkLabel::new("se-split", text)
                    .on_click(cx.listener(|this, _, window, cx| this.open_selected(true, window, cx)))
                    .into_any_element()
            };
            let label = div().line_height(metrics.line_height()).whitespace_nowrap().text_color(help_color).children(shortcut);
            div()
                .absolute()
                .right(px(INFO_INSET_X))
                .top(px(INFO_INSET_Y))
                .flex()
                .child(div().px(px(LINK_INSET)).child(link))
                .child(div().pl(px(INFO_GAP)).child(label))
        });
        info_row(&info.text, right.map(|right| right.into_any_element()), cx)
    }

    /// The results under the field, over the selected one's preview (`createSplitter`), then its
    /// info (`extendedInfoContainer`).
    fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let info = self.render_info(cx);
        let table = self.table.clone();
        let this = cx.weak_entity();
        let results = if self.previews(cx) && self.table.read(cx).selection().len() > 0 {
            jolt_ui::splitter::Splitter::new("se-preview-splitter", true, self.proportion, table, self.preview.clone())
                .minimum_sizes(RESULTS_MINIMUM_HEIGHT, 0.)
                .on_moved(move |proportion, cx| {
                    this.update(cx, |this, _| this.proportion = proportion).ok();
                    jolt_settings::AppProperties::set(SPLITTER_SERVICE_KEY, proportion.into());
                })
                .divider_color(cx.theme().color_or("Separator.separatorColor", 0x393B40))
                .into_any_element()
        } else {
            table.into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().color_or("Popup.background", 0x2B2D30))
            .child(div().flex_1().min_h_0().child(results))
            .child(info)
    }
}

/// The height of [`info_row`].
pub(crate) fn info_height(cx: &App) -> f32 {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    2. * INFO_INSET_Y + metrics.height as f32
}

/// `ExtendedInfoComponent`'s row at the bottom of a popup: `text`, and what is at its right end.
pub(crate) fn info_row(text: &str, right: Option<gpui::AnyElement>, cx: &App) -> gpui::AnyElement {
    let theme = cx.theme();
    // The label font `Advertiser.FONT_SIZE_OFFSET` steps larger (`RelativeFont.scale`).
    let medium = jolt_ui::fonts::relative_size(theme.ui_font_size, theme.int("Popup.Advertiser.fontSizeOffset", -2));
    let medium_metrics = FontMetrics::new(&theme.ui_font_family, medium, FontWeight::NORMAL, cx);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let baseline = medium_metrics.label_baseline(0, metrics.height);
    let shown = jolt_ui::strings::shorten_text_with_symbol(text, INFO_MAX_LENGTH, 0, "...");
    let label = div()
        .id("se-info")
        .text_size(medium)
        .line_height(medium_metrics.line_height())
        .whitespace_nowrap()
        .text_color(theme.color_chain(&["Popup.Advertiser.foreground", "SearchEverywhere.Advertiser.foreground"], 0x868A91))
        .child(shown);
    let label = if text.is_empty() {
        label.into_any_element()
    } else {
        HelpTooltip::new(text.to_owned()).wrap(label, "se-info-tip").into_any_element()
    };
    let background = theme.color_chain(&["Popup.Advertiser.background", "SearchEverywhere.Advertiser.background"], 0x26282C);
    div()
        .relative()
        .flex_none()
        .h(px(info_height(cx)))
        .bg(background)
        .child(div().absolute().left(px(INFO_INSET_X)).top(px(INFO_INSET_Y) + medium_metrics.top_for_baseline(baseline)).child(label))
        .children(right)
        .into_any_element()
}

#[derive(Clone, Copy)]
enum FindOption {
    Case,
    Words,
    Regex,
}

/// `SeResultJBList`: rows `List.rowHeight` tall with the popups' selection, several of which can be
/// selected, not focusable, its selection painted focused, no hover.
fn results_table(results: Rc<RefCell<Results>>, root: PathBuf, cx: &mut Context<Table>) -> Table {
    let theme = cx.theme();
    let look = TableLook {
        grid: false,
        header: false,
        row_height: Some(f32::from(jolt_ui::current_theme::list::row_height(theme))),
        hover: false,
        panel_selection: Some((theme.int("Popup.Selection.leftRightInset", 8) as f32, theme.int("Popup.Selection.arc", 8) as f32)),
        background: Some(theme.color_or("Popup.background", 0x2B2D30)),
        focusable: false,
        always_focused: true,
        selection_focused: true,
        empty_text_above_center: true,
        list_inset: LIST_INSET_Y,
        selectable: true,
        hover_selects: false,
        ..Default::default()
    };
    let shown = results.clone();
    let cell = Rc::new(move |row: usize, selected: bool, window: &mut Window, cx: &mut App| {
        let results = results.borrow();
        let width = f32::from(window.viewport_size().width);
        results.rows.get(row).map(|row| rows::cell(row, selected, &results.query, &root, width, window, cx))
    });
    let measured = cell.clone();
    let mut table = Table::new(
        vec![TableColumn::new("Results", 0.)],
        move |row, _, state, window, cx| {
            cell(row, state.selected, window, cx).map_or_else(jolt_ui::tree::paint_nothing, |cell| cell.painter)
        },
        cx,
    );
    table.set_look(look);
    table.set_cell_width(move |row, _, window, cx| measured(row, false, window, cx).map_or(0., |cell| cell.width));
    table.set_square_hints(move |row| !matches!(shown.borrow().rows.get(row), Some(Row::Text(_))));
    table.set_multiple_selection();
    table
}

/// The project's files from `root`: what git tracks and what it doesn't ignore, or, outside a
/// repository, every file under the root but hidden folders.
pub(crate) fn project_files(root: &std::path::Path) -> Vec<String> {
    if jolt_git::Repository::discover(root).is_none() {
        return folder_files(root);
    }
    let mut command = std::process::Command::new(jolt_git::executable());
    command.args(["-c", "core.quotepath=false", "ls-files", "--cached", "--others", "--exclude-standard"]).current_dir(root);
    if let Ok(output) = jolt_env::without_console(&mut command).output()
        && output.status.success()
    {
        // A repository in the project, such as another worktree, is told of as a folder.
        return String::from_utf8_lossy(&output.stdout).lines().filter(|path| !path.ends_with('/')).map(str::to_owned).collect();
    }
    folder_files(root)
}

/// The files under `root` that git tracks.
pub(crate) fn tracked_files(root: &std::path::Path) -> Vec<String> {
    if jolt_git::Repository::discover(root).is_none() {
        return Vec::new();
    }
    let mut command = std::process::Command::new(jolt_git::executable());
    command.args(["-c", "core.quotepath=false", "ls-files"]).current_dir(root);
    match jolt_env::without_console(&mut command).output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Every file under `root` but those in hidden folders.
pub(crate) fn folder_files(root: &std::path::Path) -> Vec<String> {
    let files = crate::parallel::walk_files(root, None);
    files.iter().filter_map(|path| path.strip_prefix(root).ok()).map(|path| path.to_string_lossy().replace('\\', "/")).collect()
}

impl Render for SearchEverywhere {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(window, cx);
        let field = self.render_field(window, cx);
        // `updateViewMode`: the results show with a pattern; without one the popup shrinks back to
        // the header and the field.
        self.update_size(window, cx);
        let expanded = self.expanded(cx);
        let minimum = Self::minimum_size(!expanded, cx);
        let results = expanded.then(|| self.render_results(cx));
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // `cancelOnClickOutside`: a press here closes the filter's popup, and on its button
            // does no more.
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                if this.close_filter(cx) && this.filter_bounds.get().contains(&event.position) {
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
            .bg(theme.color_or("Popup.background", 0x2B2D30))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(header)
            .child(field)
            .when_some(results, |popup, results| popup.child(results))
            .child(resize_zones(&self.mouse, minimum))
    }
}

/// `calcPopupPositionAndShow` without a saved place: centered across the frame, its middle a
/// quarter of the way down, or higher for the expanded popup to fit the screen.
fn first_place(frame: gpui::Bounds<f32>, size: gpui::Size<f32>, expanded: f32, screen: Option<gpui::Bounds<f32>>) -> gpui::Point<f32> {
    let x = (frame.size.width as i32 - size.width as i32) / 2;
    let y = frame.size.height as i32 / 4 - size.height as i32 / 2;
    let mut origin = frame.origin + gpui::point(x as f32, y as f32);
    if let Some(screen) = screen {
        let shift = origin.y + expanded - screen.bottom();
        if shift > 0. {
            origin.y = (origin.y - shift).max(screen.top());
        }
    }
    origin
}

/// Shows Search Everywhere on `tab` over `window` (`SeFrontendService.calcPositionAndShow`):
/// where it was last, else centered across the window, its middle a quarter of the way down. `initial` is the text it
/// searches for, else the tab's last.
pub(crate) fn show(
    tab: &str,
    initial: Option<String>,
    source: SearchSource,
    servers: WeakEntity<LanguageServers>,
    model: FindModel,
    area: WeakEntity<EditorArea>,
    on_choice: OnChoice,
    window: &mut Window,
    cx: &mut App,
) {
    let saved = jolt_settings::window_state::restore(source.root(), POPUP_LOCATION_KEY, window, cx);
    let extended = saved.as_ref().map(|(_, bounds)| bounds.size.map(f32::from)).filter(|size| size.width > 0.);
    let frame_handle = window.window_handle();
    let content = cx.new(|cx| SearchEverywhere::new(tab, initial, source, servers, model, area, on_choice, frame_handle, extended, cx));
    let minimum = SearchEverywhere::minimum_size(true, cx);
    let size = content.read(cx).preferred_size(true, cx).max(&minimum);
    let frame_display = window.display(cx).or_else(|| cx.primary_display());
    let (display_id, origin) = match saved {
        Some((display, bounds)) => (Some(display), bounds.origin),
        None => {
            let screen = frame_display.as_ref().map(|display| display.visible_bounds());
            let screen = jolt_ui::popup_window::allowed_bounds_on(screen, window, cx).map(|screen| screen.map(f32::from));
            let expanded = content.read(cx).preferred_size(false, cx).height;
            let origin = first_place(window.bounds().map(f32::from), size, expanded, screen).map(px);
            (frame_display.map(|display| display.id()), origin)
        }
    };
    let options = jolt_ui::popup_window::resizable_options(window, gpui::Bounds::new(origin, size.map(px)), display_id, minimum);
    let root = content.clone();
    let owned = jolt_ui::popup_window::Owned::by(window);
    cx.open_window(options, move |window, cx| {
        // A heavyweight popup (`AbstractPopup.show`), showing the default border.
        let border = jolt_ui::popup_window::default_border(cx);
        jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        root.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            owned.hold_in(window, cx);
            cx.observe_window_bounds(window, |this, window, cx| this.bounds_changed(window, cx)).detach();
            cx.subscribe_in(&this.table, window, |this, _, event, window, cx| match event {
                TableEvent::SelectionChanged(_) => {
                    this.selection_changed(cx);
                }
                // `onMouseClicked`: a click selects the row and opens it, unless it extends the
                // selection; with the preview on a double click does.
                TableEvent::Clicked { modifiers, count, .. }
                    if !modifiers.shift && !modifiers.secondary(cx) && (!this.previews(cx) || *count == 2) =>
                {
                    this.open_selected(false, window, cx);
                }
                TableEvent::ViewChanged => this.view_changed(cx),
                _ => {}
            })
            .detach();
            // `cancelOnClickOutside`: the popup closes when another window takes the focus, but not
            // for a list it shows itself. Which window is active is known once that settles.
            cx.observe_window_activation(window, move |_, window, cx| {
                if window.is_window_active() {
                    return;
                }
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    this.update_in(cx, |this, window, cx| {
                        let documented = this.documentation.as_ref().is_some_and(|documentation| documentation.read(cx).has_focus(cx));
                        let listing = this.popup.is_open() || this.mask.read(cx).is_open();
                        if !listing && !documented && cx.active_window() != Some(own) {
                            this.close(window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let focus = root.focus_handle(cx);
        window.focus(&focus, cx);
        root
    })
    .detach();
}

fn message(bundle: &str, key: &str, cx: &App) -> String {
    ActionTexts::message(bundle, key, &[], cx).unwrap_or_default().to_string()
}

fn ide_message(key: &str, cx: &App) -> String {
    message("messages.IdeBundle", key, cx)
}

fn ide_message_with(key: &str, args: &[&str], cx: &App) -> String {
    ActionTexts::message("messages.IdeBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
}

fn find_message(key: &str, cx: &App) -> String {
    message("messages.FindBundle", key, cx)
}

/// The description of the scope's button (`ScopeChooserAction.update`), with the keys of its letters (`MnemonicHelper`).
fn scope_description(cx: &App) -> String {
    let key = |letter: &str| jolt_ui::keymap_text::modifiers_text(cfg!(target_os = "macos"), true, false, false) + letter;
    crate::main_menu::message("messages.LangBundle", "action.choose.scope.p.toggle.scope.description", &[&key("O"), &key("P")], cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_place_leaves_room_to_expand() {
        let area = |x, y, width, height| gpui::Bounds::new(gpui::point(x, y), gpui::size(width, height));
        let screen = Some(area(0., 30., 1800., 1100.));
        let place = |frame| first_place(frame, gpui::size(700., 87.), 600., screen);
        assert_eq!(place(area(200., 66., 1400., 1000.)), gpui::point(550., 273.));
        // Its bottom would be 147 below the screen's.
        assert_eq!(place(area(200., 470., 1400., 1000.)), gpui::point(550., 530.));
    }
}
