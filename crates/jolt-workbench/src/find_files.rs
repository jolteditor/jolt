// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/actions/FindSelectionInPathAction.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupPanel.java
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupResultsAutoloadHandler.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupScopeUIImpl.java
// - platform/lang-impl/src/com/intellij/find/replaceInProject/ReplaceInProjectManager.java
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/DialogWrapperPeerImpl.java (show, validate)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (FindPopup, ComplexPopup)

use gpui::{App, AppContext, Context, Entity, EventEmitter, Focusable as _, Window, div, prelude::*, px};
use jolt_editor::{
    SearchOptions,
    search::{Search, SearchContext},
};
use jolt_protocol::{ConfigurationFiles, ContentHash, MatchRows, PlannedReplacements, SearchPattern, SearchedFiles};
use jolt_ui::browse_field::{Browse, choose_paths};
use jolt_ui::files::FileKind;
use jolt_ui::focus_order::FocusOrder;
use jolt_ui::keymap_text::shortcut_text;
use jolt_ui::list_selection::{self, ListSelection};
use jolt_ui::{ActionButton, ActiveTheme, PerformAction, splitter::Splitter, text_field::TextField};
use jolt_util::machine_path::MachinePathBuf;
use std::{sync::Arc, time::Duration};

mod find_model;
mod in_project;
mod search_state;
mod searching;
mod text_tab;
mod validation;
use crate::usage_preview::{Previewed, Replacement, UsagePreview};
use crate::usage_view::snippet::{self, Snippet};
use crate::workers;
use find_model::FilesSettings;
pub(crate) use find_model::{FindModel, load_settings, project_opened, save};
pub(crate) use in_project::{FindRequest, UsageScope, follow_change};
use search_state::SearchState;
use searching::found_meanwhile;
pub(crate) use searching::{Buffers, Place, TextSearch, plan_replacements, scope_of, take_usages};
pub(crate) use text_tab::{ALL_PLACES, PROJECT_FILES, SearchSource, recent_masks};
use validation::{Part, track};

pub(crate) enum FindEvent {
    Close,
    /// Replace in Files' shortcut (true) or Find in Files' in the popup.
    Mode(bool),
    /// The usages to open, in the order IntelliJ opens them.
    Open(Vec<(MachinePathBuf, usize, usize)>),
    /// The search to show in the Find tool window.
    ShowUsages(FindRequest),
    /// The replacements to make, and whether the popup closes (Replace All) or stays (Replace).
    Replace(Vec<FileChange>, bool),
}
impl EventEmitter<FindEvent> for FindFiles {}

#[derive(Clone)]
pub(crate) struct FileChange {
    pub path: MachinePathBuf,
    /// That of the text that this is a change of.
    pub stamp: ContentHash,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// `FindUsagesSettings.isShowResultsInSeparateView`: whether a search's results get a new tab.
pub(crate) fn opens_new_tab(cx: &App) -> bool {
    FilesSettings::get(cx).new_tab
}

pub(crate) fn toggle_new_tab(cx: &mut App) {
    let settings = cx.default_global::<FilesSettings>();
    settings.new_tab = !settings.new_tab;
}

/// `ReplaceInProjectManager.showReplaceAllConfirmDialog`: asks, then runs `replace`.
pub(crate) fn confirm_replace_all(
    usages: &str,
    find: &str,
    files: &str,
    replacement: &str,
    window: &mut Window,
    cx: &mut App,
    replace: impl FnOnce(&mut App) + 'static,
) {
    // FindBundle `find.replace.all.confirmation` (`.long.text` past 400 characters).
    let message = if find.encode_utf16().count() < 400 && replacement.encode_utf16().count() < 400 {
        format!("Replace {usages} occurrences of '{find}'\nacross {files} files with '{replacement}'?")
    } else {
        let shorten = |text| jolt_ui::strings::shorten_text_with_ellipsis(text, 400, 200);
        let (find, replacement) = (shorten(find), shorten(replacement));
        format!("Replace {usages} occurrences of\n'{find}'\n\nacross {files} files with\n'{replacement}'?")
    };
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: "Replace All".into(),
        message: message.into(),
        // `MessageDialogBuilder.yesNo`: `find.replace.command` and `Messages.getCancelButton`.
        options: vec!["Replace".into(), "Cancel".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Question,
        do_not_ask: None,
        help: None,
    };
    let handle = window.window_handle();
    let replace = std::cell::Cell::new(Some(replace));
    jolt_ui::alert_dialog::AlertDialog::show(
        options,
        window,
        move |choice, cx| {
            if choice == Some(0)
                && let Some(replace) = replace.take()
            {
                handle.update(cx, |_, _, cx| replace(cx)).ok();
            }
        },
        cx,
    );
}

#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub path: Arc<MachinePathBuf>,
    /// The file's name among those searched (`getPresentableFilePath`).
    pub name: Arc<str>,
    pub line: usize,
    pub start: usize,
    end: usize,
    /// The line's further matches, in the same row (`UsageInfo2UsageAdapter.merge`).
    merged: Vec<(usize, usize)>,
    stamp: ContentHash,
    pub snippet: Snippet,
}

impl Hit {
    /// `getMergedInfos`.
    pub fn matches(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        std::iter::once((self.start, self.end)).chain(self.merged.iter().copied())
    }

    fn place(&self) -> Place {
        Place { path: self.path.clone(), range: self.start..self.end, stamp: Some(self.stamp) }
    }
}

/// The action whose shortcut opens the filter popup (`MyShowFilterPopupAction`).
const SHOW_FILTER_POPUP: &str = "ShowFilterPopup";

/// A text of `FindBundle`.
fn find_message(key: &str, cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).map(|text| text.to_string()).unwrap_or_default()
}

fn find_message_with(key: &str, args: &[&str], cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
}

/// The search and replace fields' border (`JBTextArea`s in `SearchTextArea`s).
const FIELD_FRAME: jolt_ui::search_text_area::Frame = jolt_ui::search_text_area::Frame { top: 5., left: 3., bottom: 5., right: 3. };
/// `FindPopupPanel` doesn't turn islands on; its icons panel is laid out once, keeping the clear
/// button's room.
const FIELD_STYLE: jolt_ui::search_text_area::Style = jolt_ui::search_text_area::Style {
    islands: false,
    border: jolt_ui::search_text_area::FieldBorder::SearchArea,
    reserve_clear: true,
    new_line: true,
};

const SERVICE_KEY: &str = "find.popup";
const SPLITTER_SERVICE_KEY: &str = "find.popup.splitter";

/// `FindHistory`'s list of the directories searched (`FindInProjectSettings.getRecentDirectories`).
pub(crate) const RECENT_DIRECTORIES: usize = 2;

/// A scope of the scope chooser (`ScopeDescriptor`): its name, its icon and what it searches.
struct NamedScope {
    name: String,
    icon: Option<&'static str>,
    files: SearchedFiles,
}

impl NamedScope {
    /// Whether it is a `GlobalSearchScope`; the current file and the changed lines are
    /// `LocalSearchScope`s.
    fn is_global(&self) -> bool {
        !matches!(self.files, SearchedFiles::ChangedLines { .. }) && self.name != CURRENT_FILE
    }
}

/// `GlobalSearchScope.filesScope`, `LocalSearchScope`.
fn these(paths: Vec<MachinePathBuf>) -> SearchedFiles {
    SearchedFiles::These { paths: crate::workers::folders(&paths) }
}

/// IdeBundle `scope.current.file`.
const CURRENT_FILE: &str = "Current File";

/// The scopes for the popup's files (`PredefinedSearchScopeProviderImpl`, then
/// `GitSearchScopeProvider` and `ChangeListsSearchScopeProvider`), and where the Local Changes
/// start. Jolt has no libraries, scratch files or class hierarchies to search.
fn scopes(
    root: &jolt_util::machine_path::MachinePath,
    has_repository: bool,
    recent: &[MachinePathBuf],
    open: &[MachinePathBuf],
    current: Option<&jolt_util::machine_path::MachinePath>,
) -> (Vec<NamedScope>, Option<usize>) {
    let scope = |name: &str, files| NamedScope { name: name.to_owned(), icon: None, files };
    // EverythingGlobalScope's name and CoreBundle `psi.search.scope.project`.
    let mut scopes = vec![scope("All Places", SearchedFiles::Everything), scope("Project Files", SearchedFiles::Project)];
    if has_repository {
        // GitBundle `search.scope.project.git.exclude.ignored` and `search.scope.project.git.tracked`.
        scopes.push(scope("Project Files Excluding Git-ignored", SearchedFiles::Project));
        scopes.push(scope("Project Files Tracked by Git", SearchedFiles::Tracked));
    }
    // IdeBundle `scope.recent.files` (`recentFilesScope`: the open files too) and `scope.open.files`.
    let mut viewed = recent.to_vec();
    viewed.extend(open.iter().filter(|path| !recent.contains(path)).cloned());
    if !viewed.is_empty() {
        scopes.push(scope("Recently Viewed Files", these(viewed)));
    }
    if !open.is_empty() {
        scopes.push(scope("Open Files", these(open.to_vec())));
    }
    if let Some(current) = current {
        // IndexingBundle `search.scope.module` and IdeBundle `scope.current.file`.
        let module = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        scopes.push(scope(&format!("Module '{module}'"), SearchedFiles::Project));
        scopes.push(scope(CURRENT_FILE, these(vec![current.to_path_buf()])));
    }
    if !has_repository {
        return (scopes, None);
    }
    let local_changes = scopes.len();
    // VcsBundle `scope.name.changelist.all.changed.files`, `change.list.scope.provider.only.changes`
    // and `change.list.scope.provider.only.changes.in.file`.
    scopes.push(NamedScope { icon: Some("expui/fileTypes/changedFiles.svg"), ..scope("All Changed Files", SearchedFiles::Changed) });
    scopes.push(scope("Only changes uncommitted to VCS in all files", SearchedFiles::ChangedLines { file: None }));
    if let Some(current) = current {
        // `displayUrlRelativeToProject`.
        let shown = match current.strip_prefix(root) {
            Ok(relative) => format!("...{}{}", std::path::MAIN_SEPARATOR, relative.display()),
            Err(_) => current.display().to_string(),
        };
        scopes.push(scope(
            &format!("Only changes uncommitted to VCS in file {shown}"),
            SearchedFiles::ChangedLines { file: Some(crate::workers::folder(current)) },
        ));
    }
    (scopes, Some(local_changes))
}

/// `ScopeChooserCombo`'s combo box over the scopes.
fn scope_chooser(
    scopes: &[NamedScope],
    local_changes: Option<usize>,
    selected: usize,
    cx: &mut App,
) -> Entity<jolt_ui::combo_box::ComboBox> {
    cx.new(|cx| {
        let names = scopes.iter().map(|scope| scope.name.clone().into()).collect();
        let mut combo = jolt_ui::combo_box::ComboBox::new(names, selected, cx);
        combo.set_icons(scopes.iter().map(|scope| scope.icon.map(Into::into)).collect(), cx);
        // VcsBundle `change.list.scope.provider.local.changes`.
        combo.set_separators(local_changes.map(|index| (index, "Local Changes".into())).into_iter().collect());
        combo.set_list_popup();
        combo.set_width(SCOPE_COMBO_WIDTH);
        combo
    })
}

/// `FindPopupResultsAutoloadHandler.rowComparator`: the first result's file first, the others by
/// path, then line and offset.
fn compare_rows(a: &Hit, b: &Hit, first: Option<&Arc<MachinePathBuf>>) -> std::cmp::Ordering {
    (Some(&a.path) != first)
        .cmp(&(Some(&b.path) != first))
        .then_with(|| a.path.cmp(&b.path))
        .then(a.line.cmp(&b.line))
        .then(a.start.cmp(&b.start))
}

/// `REPLACE_ALL`'s keystroke text (`KeymapUtil.getKeystrokeText`).
fn replace_all_text() -> String {
    shortcut_text(&[(false, true, true, false, "enter")])
}

/// FindBundle `find.popup.filemask`, `find.open.in.new.tab.checkbox`, `find.popup.replace.all.button`.
const FILE_MASK: &str = "File mas\u{1B}k:";
const NEW_TAB: &str = "Open results in new ta\u{1B}b";
const REPLACE_ALL: &str = "Replace \u{1B}All";

/// FindBundle `find.popup.replace.selected.button`: "Replace", with the count from two selected
/// usages.
fn replace_selected_text(selected: usize) -> String {
    if selected < 2 { "Replace".to_owned() } else { format!("Replace {selected} Occurrences") }
}

/// `myNavigationHintLabel`: how to move through the results while the text to find has several lines, as Up and Down then
/// move its caret.
fn navigation_hint_text(text: &str, cx: &gpui::App) -> Option<String> {
    if !text.contains('\n') {
        return None;
    }
    let shortcut = |id| jolt_ui::popup_menu::ActionShortcuts::text(id, cx);
    let (next, previous) = (shortcut("FindNext")?, shortcut("FindPrevious")?);
    let key = "label.use.0.and.1.to.select.usages";
    jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, &[next.as_ref(), previous.as_ref()], cx)
        .map(|text| text.to_string())
}

/// `myOKHintLabel`: `KeymapUtil.getKeystrokeText(ENTER_WITH_MODIFIERS)`, Enter with Command on
/// macOS, with Control elsewhere.
fn ok_hint_text() -> String {
    let mac = cfg!(target_os = "macos");
    shortcut_text(&[(!mac, false, false, mac, "enter")])
}

/// `PopupUtil.applyPreviewTitleInsets`: the New UI's border around the preview's title.
const PREVIEW_TITLE_INSETS: [f32; 4] = [10., 20., 6., 0.];
/// The longest folder the preview's title shows (`updatePreviewRunnable`'s `maxLength`).
const PREVIEW_TITLE_MAX_LENGTH: usize = 120;

/// `UsageTableCellRenderer`'s parts for a row: the usage's text, its match marked
/// (`STYLE_SEARCH_MATCH`), its insets stripped (`stripHorizontalInsets`); and the file and line,
/// 4 in from the usage, the file dimmed when the row above is in the same file
/// (`REPEATED_FILE_ATTRIBUTES`, the info color at half alpha). A selected row's text is in the
/// selection's foreground, as the table always paints its selection focused.
fn usage_cells(
    rows: &[Hit],
    row: usize,
    selection: Option<gpui::Hsla>,
    cx: &App,
) -> Option<(jolt_ui::colored_text::ColoredCell, jolt_ui::colored_text::ColoredCell)> {
    use jolt_ui::colored_text::{ColoredCell, Fragment};
    let hit = rows.get(row)?;
    let theme = cx.theme();
    let height = f32::from(jolt_ui::current_theme::list::row_height(theme));
    let info = theme.color_or("Component.infoForeground", 0x999999);
    let (ordinal, repeated) = match selection {
        Some(selection) => (selection, selection),
        None => (info, info.opacity(0.5)),
    };
    // `CellState.modifyAttributes`.
    let chunks = snippet::fragments(&hit.snippet, selection, cx).map(|(fragment, matched)| fragment.search_match(matched));
    let usage = ColoredCell::new(height).ipad(0., 0.).append_all(chunks);
    // `StringUtil.trimMiddle`.
    let name = jolt_ui::strings::shorten_text_with_ellipsis(&hit.name, 60, 30);
    let same_file = row > 0 && rows.get(row - 1).is_some_and(|previous| previous.path == hit.path);
    let file = ColoredCell::new(height).ipad(4., 0.).append_all([
        Fragment::new(name, if same_file { repeated } else { ordinal }),
        Fragment::new(format!(" {}", hit.line + 1), ordinal),
    ]);
    Some((usage, file))
}

/// The file and line's width (`BorderLayout.EAST`: its preferred width).
fn file_width(file: &jolt_ui::colored_text::ColoredCell, window: &Window, cx: &App) -> f32 {
    file.preferred_width(window, cx)
}

/// FindBundle `find.invalid.regular.expression.error` for the library's `error`, whose last line
/// says what is wrong.
fn bad_pattern(pattern: &str, error: &str) -> String {
    let what = error.lines().last().unwrap_or_default().trim_start_matches("error: ");
    let mut chars = what.chars();
    let what: String = chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect();
    format!("Bad pattern \"{pattern}\": {what}")
}

/// `myResultsPreviewTable`: a `JBTable` of one column, no header, rows `List.rowHeight` tall
/// drawn by `UsageTableCellRenderer` (a `SelectablePanel`, `configListRendererFixedHeight`), its
/// selection always painted focused, not focusable, no hover, on the popup's background, its
/// empty text centered.
fn results_table(
    rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>>,
    root: MachinePathBuf,
    cx: &mut Context<jolt_ui::table::Table>,
) -> jolt_ui::table::Table {
    let _ = root;
    let (inset, inner, arc) = jolt_ui::current_theme::popup::selection(cx.theme());
    let render_rows = rows.clone();
    let mut table = jolt_ui::table::Table::new(
        vec![jolt_ui::table::TableColumn::new("Usages", 0.)],
        move |row, _, state, window, cx| {
            let selection = state.selected.then_some(state.foreground);
            let Some((usage, file)) = usage_cells(&render_rows.borrow(), row, selection, cx) else {
                return jolt_ui::tree::paint_nothing();
            };
            let file_width = file_width(&file, window, cx);
            std::rc::Rc::new(move |_, _| {
                div()
                    .size_full()
                    .flex()
                    .pl(px(inset + inner))
                    .pr(px(inset + inner))
                    .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(usage.clone()))
                    .child(div().flex_none().w(px(file_width)).h_full().child(file.clone()))
                    .into_any_element()
            })
        },
        cx,
    );
    table.set_cell_width(move |row, _, window, cx| {
        let Some((usage, file)) = usage_cells(&rows.borrow(), row, None, cx) else { return 0. };
        2. * (inset + inner) + usage.preferred_width(window, cx) + file.preferred_width(window, cx)
    });
    let theme = cx.theme();
    table.set_look(jolt_ui::table::TableLook {
        grid: false,
        header: false,
        row_height: Some(f32::from(jolt_ui::current_theme::list::row_height(theme))),
        hover: false,
        panel_selection: Some((inset, arc)),
        background: Some(theme.color_or("Popup.background", 0x26282C)),
        focusable: false,
        always_focused: true,
        selection_focused: false,
        empty_text_above_center: false,
        list_inset: 0.,
        selectable: true,
        hover_selects: false,
        ..Default::default()
    });
    // The table sits in `scrollContent`, a panel with the load-more row, not straight in the
    // viewport, so `TableExpandableItemsHandler.isEnabled` is false: no hints for cut-off usages.
    table.set_expandable_items_enabled(false, cx);
    table.set_multiple_selection();
    table.set_popup_menu(true);
    table
}

/// `FindPopupScopeUIImpl`'s scopes, in the toolbar's order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Project,
    Module,
    Directory,
    Custom,
}

impl Scope {
    /// FindBundle `find.popup.scope.*`, the mnemonic after `&`.
    const ALL: [(Scope, &'static str); 4] =
        [(Scope::Project, "In &Project"), (Scope::Module, "&Module"), (Scope::Directory, "&Directory"), (Scope::Custom, "&Scope")];
}

pub(crate) struct FindFiles {
    replace: bool,
    history: jolt_ui::popup_menu::ContextMenu,
    replacement: Entity<TextField>,
    /// `FindPopupDirectoryChooser`'s combo box, `FindPopupScopeUIImpl`'s module combo box and the
    /// scope chooser's.
    directory: Entity<jolt_ui::combo_box::ComboBox>,
    module: Entity<jolt_ui::combo_box::ComboBox>,
    custom_scope: Entity<jolt_ui::combo_box::ComboBox>,
    /// Moves and resizes the window, no smaller than `minimum` (`dialogWindow.setMinimumSize`).
    mouse: Entity<jolt_ui::window_mouse::WindowMouse>,
    minimum: gpui::Size<f32>,
    /// The results' share of the splitter (`loadProportion`).
    proportion: f32,
    /// The scope chooser's scopes.
    scopes: Vec<NamedScope>,
    scope: Scope,
    /// The frame's window, whose project's recent texts it adds to.
    project: gpui::WindowId,
    /// `FindModel.isWithSubdirectories`, the Directory scope's Recursive toggle.
    recursive: bool,
    /// Whether the directory chooser's file chooser is open (`getCanClose`).
    choosing: bool,
    /// The counts the info label shows, quoted by Replace All's question (`myUsagesCount`,
    /// `myFilesCount`).
    usages_count: String,
    files_count: String,
    /// The header's info label (`header.infoLabel`).
    info: String,
    root: MachinePathBuf,
    buffers: Arc<Buffers>,
    /// The open files in their tabs' order (`FileEditorManager.getOpenFiles`).
    open: Arc<Vec<MachinePathBuf>>,
    field: Entity<TextField>,
    /// `FindPopupHeader`'s file mask combo box and its check box.
    mask: Entity<jolt_ui::combo_box::ComboBox>,
    mask_on: bool,
    options: SearchOptions,
    /// Where the search and replace fields were last painted: their histories show under them.
    areas: [std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>; 2],
    validator: validation::Validator,
    /// Whether the last search's validation passed (`applyValidationResult`).
    valid: bool,
    /// Where the filter button (`myFilterContextButton`) was last painted: its popup shows under it.
    filter_button: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// `MyPinAction` (`UISettings.pinFindInPath`) and the Open results in new tab check box
    /// (`FindSettings.isShowResultsInSeparateView`).
    pinned: bool,
    new_tab: bool,
    new_tab_box: gpui::FocusHandle,
    hits: Arc<Vec<Hit>>,
    /// The other parts Tab goes to: the options (Match Case, Words, Regex, Preserve Case), File mask, and the buttons at the bottom.
    option_buttons: [gpui::FocusHandle; 4],
    mask_box: gpui::FocusHandle,
    open_button: gpui::FocusHandle,
    replace_all_button: gpui::FocusHandle,
    replace_button: gpui::FocusHandle,
    /// The panel's own window, once it has painted there.
    window: Option<gpui::AnyWindowHandle>,
    _shortcuts: Option<gpui::Subscription>,
    /// The results' table (`myResultsPreviewTable`) and the rows its renderer reads.
    table: Entity<jolt_ui::table::Table>,
    rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>>,
    status: String,
    /// `mySuggestRegexHintForEmptyResults`.
    suggest_regex: bool,
    /// Whether the last search found any usage: the preview shows, and stays once Replace has
    /// removed every row (`myPreviewSplitter`'s second component).
    has_results: bool,
    /// The results' selection as the preview last followed it.
    selection: ListSelection,
    /// `myUsagePreviewPanel`.
    preview: Entity<UsagePreview>,
    /// The search in progress: what loads, how far it has got, and where it goes on.
    pass: Pass,
    /// The matches the page being looked for has found, and whether it has started again.
    page_matches: usize,
    repeats_page: bool,
    search_state: SearchState,
    scan: Option<(TextSearch, Option<Arc<Search>>)>,
    /// The spinning icons in the header and under the rows.
    loading_icon: Entity<jolt_ui::spinning_icon::SpinningIcon>,
    loading_row_icon: Entity<jolt_ui::spinning_icon::SpinningIcon>,
    job: Option<gpui::Task<()>>,
}

/// What a search is doing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Idle,
    /// Waiting for the typing to stop.
    Scheduled,
    /// Looking for its first page, with no row yet: those of the search before still show.
    First,
    /// Looking for the rest of its first page.
    Adding,
    /// Looking for a further page.
    More,
    /// A page has come, and is being laid out.
    Finished,
}

/// The items of an editable combo box and its text, or its first item's.
fn set_items(combo: &Entity<jolt_ui::combo_box::ComboBox>, items: Vec<String>, text: Option<String>, cx: &mut App) {
    combo.update(cx, |combo, cx| {
        let text = text.or(items.first().cloned()).unwrap_or_default();
        let selected = items.iter().position(|item| *item == text).unwrap_or(0);
        combo.set_items(items.into_iter().map(Into::into).collect(), selected, cx);
        if let Some(editor) = combo.editor().cloned() {
            editor.update(cx, |field, cx| field.set_text(&text, cx));
        }
    });
}

impl FindFiles {
    pub fn new(
        root: MachinePathBuf,
        model: FindModel,
        opened: Vec<MachinePathBuf>,
        buffers: Arc<Buffers>,
        area: gpui::WeakEntity<crate::editor_area::EditorArea>,
        (recent, current): (Vec<MachinePathBuf>, Option<MachinePathBuf>),
        has_repository: bool,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // `ComboBox(200)`, editable; `init_by_model` fills it.
        let directory = cx.new(|cx| {
            let mut combo = jolt_ui::combo_box::ComboBox::editable(vec![], "", cx);
            combo.set_default_renderer();
            combo.set_width(DIRECTORY_COMBO_WIDTH);
            combo
        });
        // `FindPopupScopeUIImpl`: the project's modules (one, the project's folder, as Jolt has no
        // modules), and the scope chooser on its default scope.
        let module_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let module = cx.new(|cx| {
            let mut combo = jolt_ui::combo_box::ComboBox::new(vec![module_name.into()], 0, cx);
            combo.set_default_renderer();
            combo.set_list_popup();
            combo.set_width(SCOPE_COMBO_WIDTH);
            combo
        });
        let (scopes, local_changes) = scopes(&root, has_repository, &recent, &opened, current.as_deref());
        let last = FilesSettings::get(cx).scope.and_then(|last| scopes.iter().position(|scope| scope.name == last));
        let custom_scope = scope_chooser(&scopes, local_changes, last.unwrap_or(0), cx);
        // Each searches again when it is the scope selected.
        cx.subscribe(&module, |this, _, _: &jolt_ui::combo_box::ComboBoxEvent, cx| {
            if this.scope == Scope::Module {
                this.search(cx);
            }
        })
        .detach();
        cx.subscribe(&custom_scope, |this, combo, _: &jolt_ui::combo_box::ComboBoxEvent, cx| {
            let name = combo.read(cx).selected_text(cx).to_string();
            cx.default_global::<FilesSettings>().scope = Some(name);
            if this.scope == Scope::Custom {
                this.search(cx);
            }
        })
        .detach();
        let replacement = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            // The results move on Up and Down.
            field.claim_keys(&["up", "down"]);
            field
        });
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_multiline(cx);
            field.claim_keys(&["up", "down"]);
            field
        });
        // `SearchTextArea`'s text areas: their first line at the top, their empty text
        // (`find.popup.search.empty.text`, `find.popup.replace.empty.text`) while unfocused.
        for (area, placeholder) in [(&field, "Search"), (&replacement, "Replace")] {
            area.update(cx, |f, cx| {
                f.set_placeholder(placeholder);
                f.set_style(jolt_ui::text_field::TextFieldStyle {
                    top_aligned: true,
                    placeholder: jolt_ui::text_field::PlaceholderShows::Unfocused,
                    ..jolt_ui::form::field_style(cx)
                });
            });
        }
        let mask = cx.new(|cx| {
            let mut combo = jolt_ui::combo_box::ComboBox::editable(vec![], "", cx);
            combo.set_default_renderer();
            combo
        });
        cx.subscribe(&field, |this, _, _, cx| this.search(cx)).detach();
        cx.subscribe(&replacement, |this, _, _, cx| {
            if this.options.regex {
                let validation = this.validation(cx);
                this.update_validator(validation, cx);
            }
        })
        .detach();
        if let Some(editor) = directory.read(cx).editor().cloned() {
            cx.subscribe(&editor, |this, _, _, cx| this.search(cx)).detach();
        }
        if let Some(editor) = mask.read(cx).editor().cloned() {
            // `FindPopupPanel.onFileMaskChanged`.
            cx.subscribe(&editor, |this, _, _, cx| {
                this.mask.update(cx, |mask, cx| mask.commit_text(cx));
                this.search(cx);
            })
            .detach();
        }
        TextField::focus(&field, window, cx);
        let rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>> = Default::default();
        let table = cx.new(|cx| results_table(rows.clone(), root.clone(), cx));
        cx.subscribe_in(&table, window, |this, _, event: &jolt_ui::table::TableEvent, window, cx| match event {
            jolt_ui::table::TableEvent::SelectionChanged(_) => {
                if *this.table.read(cx).selection() != this.selection {
                    this.selection_changed(cx);
                }
            }
            jolt_ui::table::TableEvent::DoubleClicked(_) => this.open(cx),
            jolt_ui::table::TableEvent::Clicked { .. }
            | jolt_ui::table::TableEvent::DoublePressed(_)
            | jolt_ui::table::TableEvent::CellPressed(..)
            | jolt_ui::table::TableEvent::ColumnsChanged
            | jolt_ui::table::TableEvent::Sorted(_)
            | jolt_ui::table::TableEvent::HiddenNodeFound(_)
            | jolt_ui::table::TableEvent::RowsExchanged(..)
            | jolt_ui::table::TableEvent::RowDropped { .. } => {}
            // `transferFocus`: the table is not in the order (`ListFocusTraversalPolicy`), so the
            // focus goes to the default component, the first: the search field.
            jolt_ui::table::TableEvent::ViewChanged => this.results_view_changed(cx),
            jolt_ui::table::TableEvent::Pressed => TextField::focus(&this.field, window, cx),
            jolt_ui::table::TableEvent::ContextMenu(position) => this.show_results_menu(*position, window, cx),
        })
        .detach();
        let preview = cx.new(|_| UsagePreview::new(area));
        let mut panel = Self {
            history: Default::default(),
            replace,
            replacement,
            directory,
            module,
            custom_scope,
            scopes,
            mouse: cx.new(|_| Default::default()),
            minimum: Default::default(),
            proportion: jolt_settings::AppProperties::get(SPLITTER_SERVICE_KEY).and_then(|value| value.as_f64()).unwrap_or(0.33) as f32,
            project: window.window_handle().window_id(),
            scope: Scope::Project,
            recursive: true,
            choosing: false,
            usages_count: String::new(),
            files_count: String::new(),
            info: String::new(),
            root,
            open: Arc::new(opened),
            buffers,
            field,
            mask,
            mask_on: false,
            options: SearchOptions::default(),
            filter_button: Default::default(),
            areas: Default::default(),
            validator: Default::default(),
            valid: true,
            pinned: false,
            new_tab: FilesSettings::get(cx).new_tab,
            new_tab_box: cx.focus_handle(),
            hits: Arc::default(),
            option_buttons: std::array::from_fn(|_| cx.focus_handle()),
            mask_box: cx.focus_handle(),
            open_button: cx.focus_handle(),
            replace_all_button: cx.focus_handle(),
            replace_button: cx.focus_handle(),
            window: None,
            _shortcuts: None,
            table,
            rows,
            status: String::new(),
            suggest_regex: true,
            has_results: false,
            selection: ListSelection::new(),
            preview,
            pass: Pass::Idle,
            page_matches: 0,
            repeats_page: false,
            search_state: Default::default(),
            scan: None,
            loading_icon: cx.new(|_| Default::default()),
            loading_row_icon: cx.new(|_| Default::default()),
            job: None,
        };
        let this = cx.weak_entity();
        panel.table.update(cx, |table, _| {
            table.set_empty_lines(move |cx| this.upgrade().map(|panel| panel.read(cx).empty_lines(&this, cx)).unwrap_or_default())
        });
        // `IdeKeyEventDispatcher` takes a component's custom shortcuts before the keymap's actions on the same keys.
        let this = cx.weak_entity();
        let shortcuts = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle())
                    && !this.history.is_open()
                    && this.custom_shortcut(&event.keystroke, window, cx)
                {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        panel._shortcuts = Some(shortcuts);
        panel.init_by_model(&model, replace, cx);
        panel.search(cx);
        panel
    }

    /// The panel's width, inside the root's border.
    fn panel_width(window: &Window, cx: &App) -> f32 {
        f32::from(window.viewport_size().width) - 2. * jolt_ui::popup_window::border_inset(jolt_ui::popup_window::root_border(cx))
    }

    /// `scheduleResultsUpdate`: a new search in 100 ms, the results so far staying until its first
    /// ones.
    fn search(&mut self, cx: &mut Context<Self>) {
        self.pass = Pass::Scheduled;
        // `MySwitchStateToggleAction.setSelected`: no hint once the option has been used.
        self.suggest_regex &= !self.options.regex;
        cx.notify();
        self.job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            this.update(cx, |this, cx| this.start_search(cx)).ok();
        }));
    }

    /// `resetUi`, and the empty text (`showEmptyText`).
    fn reset_ui(&mut self, status: impl Into<String>, cx: &mut Context<Self>) {
        self.preview.update(cx, |preview, _| preview.stop());
        self.pass = Pass::Idle;
        self.set_hits(Arc::default(), cx);
        self.info.clear();
        self.has_results = false;
        self.status = status.into();
        cx.notify();
    }

    /// `FindPopupResultsAutoloadHandler.start`.
    fn start_search(&mut self, cx: &mut Context<Self>) {
        self.search_state = SearchState::default();
        self.repeats_page = false;
        self.set_loading_row(false, cx);
        let validation = self.validation(cx);
        self.update_validator(validation.clone(), cx);
        self.valid = validation.is_none();
        // `isValidationOnReplaceComponent`: a malformed replacement doesn't stop the search.
        if let Some((_, message)) = validation.filter(|(part, _)| *part != Part::Replace) {
            return self.reset_ui(message, cx);
        }
        let Some(root) = self.search_root(cx) else { return };
        let search = Search::new(self.field.read(cx).text(), self.options).and_then(Result::ok).map(Arc::new);
        self.status = SEARCHING.into();
        let rows = if self.replace { MatchRows::PerMatch } else { MatchRows::PerLine };
        let scan = self.text_search(&root, rows, cx);
        self.run_pass((scan, search), false, cx);
    }

    /// The search that the popup describes.
    fn text_search(&self, root: &jolt_util::machine_path::MachinePath, rows: MatchRows, cx: &App) -> TextSearch {
        let text = self.field.read(cx).text().to_owned();
        TextSearch {
            scope: scope_of(root, &self.root, self.searched_files(cx)),
            pattern: (!text.is_empty()).then_some(SearchPattern { text, options: self.options }),
            mask: self.file_mask(cx),
            open: self.open.to_vec(),
            configuration: ConfigurationFiles::LeftOut,
            rows,
            after: None,
        }
    }

    /// `tryLoadMore`: the next page, unless one is loading or there is none.
    fn try_load_more(&mut self, cx: &mut Context<Self>) {
        if self.search_state.exhausted || self.pass != Pass::Idle || self.hits.is_empty() {
            return;
        }
        let Some(scan) = self.scan.clone() else { return };
        self.set_loading_row(true, cx);
        self.run_pass(scan, true, cx);
    }

    /// `runPass`: a page of the search `scan` is at.
    fn run_pass(&mut self, (mut scan, search): (TextSearch, Option<Arc<Search>>), load_more: bool, cx: &mut Context<Self>) {
        self.pass = if load_more { Pass::More } else { Pass::First };
        cx.notify();
        self.page_matches = 0;
        let shown = |path: &jolt_util::machine_path::MachinePath| {
            let hits = self.hits.iter().filter(|hit| *hit.path == path);
            hits.flat_map(Hit::matches).map(|(start, end)| start..end).collect()
        };
        let mut page = scan.page(&self.buffers, SearchState::page_limit(load_more), shown, cx);
        // A further page's rows go after those before it, which keep their places.
        let frozen = if load_more { self.hits.len() } else { 0 };
        self.job = Some(cx.spawn(async move |this, cx| {
            let (mut count, mut added) = (0, 0);
            loop {
                let (files, end) = found_meanwhile(&mut page).await;
                let matches = files.iter().map(|file| file.count).sum();
                let rows: Vec<_> = files.into_iter().flat_map(|file| Hit::of_file(&page.machine, file)).collect();
                count += matches;
                added += rows.len();
                if matches > 0 && this.update(cx, |this, cx| this.add_rows(rows, matches, frozen, cx)).is_err() {
                    return;
                }
                if let Some(end) = end {
                    scan.after = end.after;
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.scan = Some((scan, search));
                this.finish_pass(count, added, load_more, cx);
            })
            .ok();
        }));
    }

    /// `handleIncomingRow`: a new search's first row takes the place of the rows before, and is
    /// selected; the others go where they sort, after the first `frozen` rows.
    fn add_rows(&mut self, rows: Vec<Hit>, matches: usize, frozen: usize, cx: &mut Context<Self>) {
        self.search_state.occurrences += matches;
        self.page_matches += matches;
        for hit in &rows {
            self.search_state.record_file(&hit.path);
        }
        let mut rows = rows.into_iter();
        if self.pass == Pass::First
            && let Some(first) = rows.next()
        {
            self.pass = Pass::Adding;
            self.has_results = true;
            self.search_state.first_result = Some(first.path.clone());
            self.set_hits(Arc::new(vec![first]), cx);
            self.select(0, cx);
        }
        // `containsRowKey`: a page that started again finds the rows it had added.
        let known: std::collections::HashSet<_> = if self.repeats_page && frozen > 0 {
            self.hits.iter().map(|hit| (hit.path.clone(), hit.start)).collect()
        } else {
            Default::default()
        };
        let rows = rows.filter(|hit| !known.contains(&(hit.path.clone(), hit.start)));
        let mut places = Vec::new();
        // Let go of, so that the rows are changed in place.
        *self.rows.borrow_mut() = Arc::default();
        let hits = Arc::make_mut(&mut self.hits);
        for hit in rows {
            let first = self.search_state.first_result.as_ref();
            let frozen = frozen.min(hits.len());
            let place = frozen + hits[frozen..].partition_point(|row| compare_rows(row, &hit, first).is_lt());
            hits.insert(place, hit);
            places.push(place);
        }
        *self.rows.borrow_mut() = self.hits.clone();
        self.table.update(cx, |table, cx| places.into_iter().for_each(|place| table.insert_row(place, cx)));
        self.update_info_label(self.search_state.occurrences, self.search_state.file_count(), false);
        cx.notify();
    }

    /// `onFinish`, with the matches the page found and the rows it added.
    fn finish_pass(&mut self, count: usize, added: usize, load_more: bool, cx: &mut Context<Self>) {
        // `onStop`: FindBundle `message.nothingFound` under the rows, if any, which shows once
        // Replace has removed them all.
        self.status = NOTHING_FOUND.into();
        self.search_state.record_page(load_more, count, added);
        self.repeats_page = false;
        if !load_more && count == 0 {
            self.pass = Pass::Idle;
            return self.reset_ui(NOTHING_FOUND, cx);
        }
        self.update_info_label(self.search_state.occurrences, self.search_state.file_count(), !self.search_state.exhausted);
        // Whether to load more is decided once the rows are laid out.
        self.pass = Pass::Finished;
        self.table.update(cx, |table, cx| table.report_view(cx));
        cx.notify();
    }

    /// The rows were laid out or scrolled. After a page: another one while the rows don't fill the
    /// view or it is at their end (`onFinish`). Else: another one near the end
    /// (`installLoadMoreScrollListener`).
    fn results_view_changed(&mut self, cx: &mut Context<Self>) {
        let (view, rows) = self.table.read(cx).view(cx);
        let viewport = f32::from(view.viewport);
        if viewport <= 0. {
            return;
        }
        // `isUserAtBottomWithValue`, by the scroll pane's height.
        let left = f32::from(view.content - view.viewport - view.offset);
        let at_bottom = left < ((viewport + RESULTS_BOTTOM) / 2.).trunc().max(50.);
        if self.pass != Pass::Finished {
            if at_bottom {
                self.try_load_more(cx);
            }
            return;
        }
        self.pass = Pass::Idle;
        let state = &self.search_state;
        if !state.exhausted && !state.autoload_stalled && (rows <= viewport || at_bottom) {
            self.try_load_more(cx);
        } else {
            self.set_loading_row(false, cx);
        }
    }

    /// `myLoadMoreRow`: the spinning icon under the last row, 4 above and below it
    /// (`FlowLayout`), in line with the rows' text.
    fn set_loading_row(&mut self, visible: bool, cx: &mut Context<Self>) {
        let (inset, inner, _) = jolt_ui::current_theme::popup::selection(cx.theme());
        let icon = self.loading_row_icon.clone();
        let footer: std::rc::Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyElement> = std::rc::Rc::new(move |_, _| {
            div().size_full().pl(px(inset + inner)).pt(px(LOADING_ROW_GAP)).child(icon.clone()).into_any_element()
        });
        let footer = visible.then_some((LOADING_ICON + 2. * LOADING_ROW_GAP, footer));
        self.table.update(cx, |table, cx| table.set_footer(footer, cx));
    }

    /// Whether the Replace buttons are off for a new search (`onSearchStarted`).
    fn first_pass(&self) -> bool {
        self.pass == Pass::First
    }

    /// `updateInfoLabel`: FindBundle `message.matches.in.files`, or `.incomplete` while more
    /// results could be loaded, and the counts `showReplaceAllConfirmDialog` quotes; nothing
    /// without results.
    fn update_info_label(&mut self, occurrences: usize, files: usize, loading_more: bool) {
        if occurrences == 0 {
            self.info.clear();
            return;
        }
        let plus = if loading_more { "+" } else { "" };
        self.usages_count = format!("{occurrences}{plus}");
        self.files_count = format!("{files}{plus}");
        self.info = format!(
            "{occurrences}{plus} {} in {files}{plus} {}",
            if occurrences == 1 { "match" } else { "matches" },
            if files == 1 { "file" } else { "files" }
        );
    }

    /// The folder the scope searches: the project's, or the Directory scope's, in the project or
    /// not, if it is there (`FindInProjectUtil.getDirectory`).
    fn search_root(&self, cx: &App) -> Option<MachinePathBuf> {
        if self.scope != Scope::Directory {
            return Some(self.root.clone());
        }
        let path = self.root.on_same_machine(self.directory.read(cx).selected_text(cx).as_ref());
        // Without an answer in time the worker looks there, and finds nothing if it isn't a folder.
        let may_be = matches!(crate::files::known(&path, cx), None | Some(FileKind::Folder));
        (path.is_absolute() && may_be).then_some(path)
    }

    /// Which files under the scope's folder are searched.
    fn searched_files(&self, cx: &App) -> SearchedFiles {
        match self.scope {
            Scope::Custom => {
                self.scopes.get(self.custom_scope.read(cx).selected()).map_or(SearchedFiles::Project, |scope| scope.files.clone())
            }
            Scope::Directory if !self.recursive => SearchedFiles::Directory,
            Scope::Directory => SearchedFiles::Subdirectories,
            _ => SearchedFiles::Project,
        }
    }

    /// The Recursive toggle's action (`MyRecursiveDirectoryAction.setSelected`).
    fn toggle_recursive(&mut self, cx: &mut Context<Self>) {
        self.recursive = !self.recursive;
        self.search(cx);
    }

    /// The directory chooser's browse button: a chooser of one folder, which the popup stays open
    /// under; then the combo box takes the focus, and the folder if one was chosen.
    fn choose_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing = true;
        let this = cx.weak_entity();
        let chosen = move |folders: Vec<MachinePathBuf>, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.choosing = false;
                let Some(editor) = this.directory.read(cx).editor().cloned() else { return };
                TextField::focus(&editor, window, cx);
                if let Some(folder) = folders.first() {
                    // The field tells its change, which searches.
                    editor.update(cx, |field, cx| field.set_text(&folder.display().to_string(), cx));
                    this.search(cx);
                }
            })
            .ok();
        };
        let start = self.root.as_local().is_none().then(|| self.root.clone());
        choose_paths(Browse::Folder, false, None, start, window, cx, chosen);
    }

    /// The file mask, when its check box is on (`FindModel.getFileFilter`).
    fn file_mask(&self, cx: &App) -> String {
        if self.mask_on { self.mask.read(cx).selected_text(cx).to_string() } else { String::new() }
    }

    /// `initByModel`.
    pub(crate) fn init_by_model(&mut self, model: &FindModel, replace: bool, cx: &mut Context<Self>) {
        self.replace = replace;
        self.options = model.options;
        self.recursive = model.recursive;
        self.scope = model.scope;
        let [searches, replacements, mut directories] = jolt_editor::FindHistory::recents(self.project, cx);
        // `FindPopupDirectoryChooser.initByModel`: the model's directory, if any, then the recent
        // ones, newest first, or an empty item; the first is the one selected.
        if let Some(directory) = model.directory.as_ref().filter(|directory| !directory.is_empty()) {
            directories.retain(|recent| recent != directory);
            directories.insert(0, directory.clone());
        }
        if directories.is_empty() {
            directories.push(String::new());
        }
        set_items(&self.directory, directories, None, cx);
        self.mask_on = model.file_mask.as_ref().is_some_and(|mask| !mask.is_empty());
        let masks = FilesSettings::get(cx).recent_masks.into_iter().rev().collect();
        set_items(&self.mask, masks, model.file_mask.clone(), cx);
        let on = self.mask_on;
        self.mask.update(cx, |combo, cx| combo.set_enabled(on, cx));
        let recent = |texts: Vec<String>| texts.into_iter().next().unwrap_or_default();
        let (query, replacement) = match &model.query {
            Some(query) => (query.clone(), model.replacement.clone()),
            None => (recent(searches), recent(replacements)),
        };
        if self.field.read(cx).text() != query {
            self.field.update(cx, |field, cx| field.set_text(&query, cx));
        }
        self.replacement.update(cx, |field, cx| field.set_text(&replacement, cx));
        cx.notify();
    }

    /// The popup as a search (`applyTo`), given the project's last one.
    fn model(&self, last: &FindModel, cx: &App) -> FindModel {
        FindModel {
            query: Some(self.field.read(cx).text().to_owned()),
            replacement: if self.replace { self.replacement.read(cx).text().to_owned() } else { last.replacement.clone() },
            options: self.options,
            file_mask: self.mask_on.then(|| self.file_mask(cx)),
            scope: self.scope,
            directory: (self.scope == Scope::Directory).then(|| self.directory.read(cx).selected_text(cx).to_string()),
            recursive: self.recursive,
        }
    }

    /// `saveSettings`, as the popup closes: the project's model takes the search, and the recent
    /// texts and the application's settings with it.
    pub(crate) fn save_settings(&self, model: &mut FindModel, cx: &mut App) {
        self.close_validation(cx);
        *model = self.model(model, cx);
        self.remember(cx);
        model.update_settings(cx);
    }

    /// `FindInProjectUtil.getTitleForScope`.
    fn scope_title(&self, cx: &App) -> String {
        let title = match self.scope {
            Scope::Project => find_message("find.scope.project.title", cx),
            Scope::Module => {
                let module = self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                find_message_with("find.scope.module.title", &[&module], cx)
            }
            Scope::Directory => find_message_with("find.scope.directory.title", &[&self.directory.read(cx).selected_text(cx)], cx),
            Scope::Custom => self.scopes.get(self.custom_scope.read(cx).selected()).map(|scope| scope.name.clone()).unwrap_or_default(),
        };
        let mask = self.file_mask(cx);
        if mask.is_empty() { title } else { format!("{title} {}", find_message_with("find.scope.files.with.mask", &[&mask], cx)) }
    }

    /// `doOK(true)`: the search goes to the Find tool window, unless something is wrong with it,
    /// which an error dialog says.
    fn open_in_find_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, message)) = self.validation(cx) {
            return jolt_editor::replacement::show_error("Error", message, window, cx);
        }
        let Some(folder) = self.search_root(cx) else { return };
        let mut model = self.model(&FindModel::new(cx), cx);
        model.query = Some(self.field.read(cx).text().to_owned());
        cx.emit(FindEvent::ShowUsages(FindRequest {
            model,
            files: self.searched_files(cx),
            folder,
            project: self.root.clone(),
            scope: self.scope_title(cx),
            replace: self.replace,
            search: Search::new(self.field.read(cx).text(), self.options).and_then(Result::ok).map(Arc::new),
            mask: self.file_mask(cx),
            asks: true,
            project_files: false,
        }));
    }

    /// `FindManagerImpl.changeGlobalSettings`.
    fn remember(&self, cx: &mut App) {
        jolt_editor::FindHistory::remember(self.project, 0, self.field.read(cx).text().to_owned(), cx);
        if self.replace {
            jolt_editor::FindHistory::remember(self.project, 1, self.replacement.read(cx).text().to_owned(), cx);
        }
        if self.scope == Scope::Directory {
            let directory = self.directory.read(cx).selected_text(cx).to_string();
            jolt_editor::FindHistory::remember(self.project, RECENT_DIRECTORIES, directory, cx);
        }
    }

    /// The results changed: the table's model with them.
    fn set_hits(&mut self, hits: Arc<Vec<Hit>>, cx: &mut Context<Self>) {
        *self.rows.borrow_mut() = hits.clone();
        let count = hits.len();
        self.hits = hits;
        self.table.update(cx, |table, cx| {
            table.set_row_count(count, cx);
        });
        self.selection = ListSelection::new();
    }

    /// `showEmptyText`: FindBundle `message.type.search.query` before anything is asked for, else
    /// the search's state; after a search, with the options used, which may be why nothing was
    /// found, and a link that clears them, or searches with a regular expression.
    fn empty_lines(&self, this: &gpui::WeakEntity<Self>, cx: &App) -> Vec<jolt_ui::status_text::StatusLine> {
        use jolt_ui::{search_text_area::option_text, status_text::StatusLine};
        let query = self.field.read(cx).text();
        if query.is_empty() && !self.mask_on {
            return vec![StatusLine::text("Type search query to find in files", cx)];
        }
        if self.status.is_empty() || self.status == SEARCHING {
            return vec![StatusLine::text(self.status.clone(), cx)];
        }
        let full = |(text, shortcut): (String, String)| format!("{text} {shortcut}").trim().to_owned();
        let mut used = Vec::new();
        for (on, key) in [
            (self.options.case_sensitive, "find.popup.case.sensitive"),
            (self.options.whole_words, "find.whole.words"),
            (self.options.regex, "find.regex"),
        ] {
            if on {
                used.push(option_text(key, cx));
            }
        }
        // A search for text that reads as a regular expression.
        let regex_symbols = |c: char| ".$|()[]{}^?*+\\".contains(c);
        let could_be_regex = self.suggest_regex
            && !self.options.regex
            && query.contains(regex_symbols)
            && matches!(Search::new(query, SearchOptions { regex: true, ..Default::default() }), Some(Ok(_)));
        if could_be_regex {
            used.push(option_text("find.regex", cx));
        }
        if !self.file_mask(cx).is_empty() {
            // `cbFileFilter`'s text without its colon.
            let (text, shortcut) = option_text("find.popup.filemask", cx);
            used.push((text.replace(':', ""), shortcut));
        }
        if self.options.context != SearchContext::Any {
            used.push((find_message("message.nothingFound.context.filter", cx), String::new()));
        }
        let not_recursive = self.scope == Scope::Directory && !self.recursive;
        // The dot is a fragment of its own, measured apart (`emptyText.appendText(".")`).
        let mut first = StatusLine::text(self.status.clone(), cx);
        if used.is_empty() && !not_recursive {
            return vec![first];
        }
        first = first.append_text(".", cx);
        let mut lines = vec![first];
        let link = |run: fn(&mut Self, &mut Context<Self>)| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| _ = this.update(cx, run)
        };
        if not_recursive {
            lines.push(StatusLine::link(RECURSIVELY_HINT, link(Self::toggle_recursive), cx));
        }
        if used.is_empty() {
            return lines;
        }
        lines.push(StatusLine::text(" ", cx));
        // `RESET_FILTERS`.
        let reset = format!(" {}", shortcut_text(&[(false, true, true, false, "backspace")]));
        if could_be_regex {
            // FindBundle `message.nothingFound.search.with.regex`.
            let (_, shortcut) = option_text("find.regex", cx);
            let with_regex = link(|this, cx| {
                this.options.regex = true;
                this.suggest_regex = false;
                this.search(cx);
            });
            lines.push(StatusLine::link("Search with Regex", with_regex, cx).append_text(format!(" {shortcut}"), cx));
        } else if used.len() > 1 {
            // `message.nothingFound.used.options` and `message.nothingFound.clearAll`.
            lines.push(StatusLine::text("Search options used:", cx));
            lines.push(StatusLine::text(used.into_iter().map(full).collect::<Vec<_>>().join("  "), cx));
            lines.push(StatusLine::link("Clear all options", link(Self::reset_all_filters), cx).append_text(reset, cx));
        } else {
            // `message.nothingFound.used.option` and `message.nothingFound.clearOption`.
            lines.push(StatusLine::text(format!("Search option used: {}", used[0].0), cx));
            lines.push(StatusLine::link("Clear option", link(Self::reset_all_filters), cx).append_text(reset, cx));
        }
        lines
    }

    /// The selected usages, by row.
    fn selected_hits(&self) -> impl DoubleEndedIterator<Item = &Hit> {
        self.selection.rows().filter_map(|row| self.hits.get(row))
    }

    /// What the preview says a usage is replaced by: in the replace state with a regular expression
    /// (`FindInProjectUtil.setupViewPresentation`).
    fn preview_replacement(&self, cx: &App) -> Option<Replacement> {
        let search = self.scan.as_ref().and_then(|(_, search)| search.as_ref()).filter(|search| self.replace && search.options().regex)?;
        Some(Replacement { search: search.clone(), text: self.replacement.read(cx).text().to_owned() })
    }

    /// The file's document changed, in the preview, an editor or by Replace: the usages in it
    /// follow the change (their range markers), and the preview shows it.
    pub(super) fn document_changed(
        &mut self,
        path: &jolt_util::machine_path::MachinePath,
        source: &Entity<jolt_editor::Editor>,
        change: &jolt_editor::DocumentChange,
        cx: &mut Context<Self>,
    ) {
        let doc = source.read(cx).document().clone();
        Arc::make_mut(&mut self.buffers).add(path.to_path_buf(), doc, true);
        if self.hits.iter().any(|hit| *hit.path == path) {
            for hit in Arc::make_mut(&mut self.hits).iter_mut().filter(|hit| *hit.path == path) {
                // A usage whose text is gone has no place left: it finds nothing to replace.
                let range = jolt_editor::apply_change(hit.start..hit.end, change).unwrap_or_default();
                (hit.start, hit.end) = (range.start, range.end);
                for (start, end) in &mut hit.merged {
                    let range = jolt_editor::apply_change(*start..*end, change).unwrap_or_default();
                    (*start, *end) = (range.start, range.end);
                }
            }
            *self.rows.borrow_mut() = self.hits.clone();
        }
        self.preview.update(cx, |preview, cx| preview.document_changed(path, source, change, cx));
        self.restart_pass(path, cx);
        cx.notify();
    }

    /// The document of `path` changed: a page being looked for that has yet to search it, or is
    /// searching it on from the page before, starts again.
    fn restart_pass(&mut self, path: &jolt_util::machine_path::MachinePath, cx: &mut Context<Self>) {
        let searched = self.hits.iter().any(|hit| **hit.path == *path);
        match self.pass {
            Pass::First => self.start_search(cx),
            Pass::Adding if !searched => self.start_search(cx),
            Pass::More if !searched || self.scan.as_ref().is_some_and(|(scan, _)| scan.goes_on_in(path)) => {
                self.pass = Pass::Idle;
                self.search_state.occurrences -= std::mem::take(&mut self.page_matches);
                self.repeats_page = true;
                self.try_load_more(cx);
            }
            Pass::Adding | Pass::More | Pass::Idle | Pass::Scheduled | Pass::Finished => {}
        }
    }

    /// The file's document was read again from disk.
    pub(super) fn document_reloaded(&mut self, path: &jolt_util::machine_path::MachinePath, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.buffers).remove(path);
        self.restart_pass(path, cx);
        if self.preview.read(cx).shows(path) {
            self.selection_changed(cx);
        }
    }

    /// `previewPanel`: `myUsagePreviewTitle` over the preview's editor.
    fn preview_pane(&self, hit: Option<&Hit>, cx: &App) -> gpui::AnyElement {
        let theme = cx.theme();
        let height = jolt_ui::colored_text::ColoredCell::preferred_height(cx);
        let [top, left, bottom, right] = PREVIEW_TITLE_INSETS;
        let one_file = hit.is_some_and(|first| self.selected_hits().all(|hit| hit.path == first.path));
        let Some(hit) = hit.filter(|_| one_file) else {
            // Nothing to preview, which the preview says; the title is cleared.
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_none().h(px(top + height + bottom)))
                .child(held(div()).flex_1().min_h_0().child(self.preview.clone()))
                .into_any_element();
        };
        let name = hit.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // `getPresentablePath` of the file's folder: from the project's folder when inside it,
        // else from the home folder; `trimMiddle` to 120.
        let folder = hit.path.parent().map(|folder| {
            let path = match folder.strip_prefix(&self.root) {
                Ok(relative) if !relative.as_os_str().is_empty() => relative.display().to_string(),
                _ => crate::project_widget::path_to_display(folder),
            };
            jolt_ui::strings::shorten_text_with_ellipsis(&path, PREVIEW_TITLE_MAX_LENGTH, PREVIEW_TITLE_MAX_LENGTH / 2)
        });
        let mut title = jolt_ui::colored_text::ColoredCell::new(height)
            .append(jolt_ui::colored_text::Fragment::new(name, theme.color_or("Label.foreground", 0xDFE1E5)));
        if let Some(folder) = folder {
            // `spaceAndThinSpace`, in `UIUtil.getContextHelpForeground` (`Label.infoForeground`).
            title = title.append(jolt_ui::colored_text::Fragment::new(
                format!(" \u{2009}{folder}"),
                theme.color_or("Label.infoForeground", 0x8C8C8C),
            ));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().pt(px(top)).pl(px(left)).pb(px(bottom)).pr(px(right)).h(px(top + height + bottom)).child(title))
            .child(held(div()).flex_1().min_h_0().child(self.preview.clone()))
            .into_any_element()
    }

    /// `setSelectionInterval` with one row, its usage previewed.
    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.select(Some(row), cx));
        self.selection_changed(cx);
    }

    /// An action of the results' action map (`ScrollingUtil`'s, installed on the text areas).
    fn perform_table_action(&mut self, action: &str, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.perform_action(action, cx));
    }

    /// `findNextAction` and `findPreviousAction`: the row beside the first selected one
    /// (`getSelectedRow`), alone.
    fn select_beside(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(row) = self.selection.min() else { return };
        self.table.update(cx, |table, cx| {
            table.select(Some(row), cx);
            table.perform_action(action, cx);
        });
    }

    /// The results' `ListSelectionListener` (`updatePreview`): the selected usages' file is read
    /// for the preview, unless they are in several files or there are none (`releaseEditor`).
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.selection = self.table.read(cx).selection().clone();
        let previewed = Previewed::new(self.selected_hits().flat_map(|hit| hit.matches().map(|range| (hit.path.clone(), range))));
        // Once Replace has removed every row, the preview stays.
        if previewed == Previewed::Nothing && self.hits.is_empty() {
            return;
        }
        let buffers = self.buffers.clone();
        self.preview.update(cx, |preview, cx| preview.show(previewed, buffers, cx));
    }

    /// `myReplaceSelectedButton`: the selected usages replaced, their rows removed
    /// (`tableModel.removeRow`) and the row at its index selected
    /// (`ScrollingUtil.ensureSelectionExists`), the popup left open.
    fn replace_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_pass() {
            return;
        }
        // `getMinSelectionIndex`.
        let Some(row) = self.selection.min() else { return };
        if !matches!(Search::new(self.field.read(cx).text(), self.options), Some(Ok(_))) {
            return;
        }
        let replacement = self.replacement.read(cx).text().to_owned();
        let places: Vec<_> = self.selected_hits().map(Hit::place).collect();
        let pattern = SearchPattern { text: self.field.read(cx).text().to_owned(), options: self.options };
        let planned = plan_replacements(&places, &self.buffers, pattern, replacement, cx);
        let planned = workers::then_in(planned, self, window, cx, move |this, planned, window, cx| {
            if let Some(planned) = planned {
                this.replace_planned(row, &places, planned, window, cx);
            }
        });
        workers::detach(planned);
    }

    /// The first of the usages was in `row`.
    fn replace_planned(&mut self, row: usize, places: &[Place], planned: PlannedReplacements, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(malformed) = planned.malformed.into_iter().next() {
            return jolt_editor::replacement::show_error(jolt_editor::replacement::ERROR_TITLE, malformed.message, window, cx);
        }
        self.remember(cx);
        let mut hits = (*self.hits).clone();
        hits.retain(|hit| !places.iter().any(|place| place.path == hit.path && place.range.start == hit.start));
        // The info label keeps its counts (`onRowRemoved` only forgets the row).
        self.set_hits(Arc::new(hits), cx);
        let machine = self.buffers.machine();
        cx.emit(FindEvent::Replace(planned.files.into_iter().map(|file| FileChange::of(&machine, file)).collect(), false));
        // The next usage shows once the document has the replacement.
        cx.spawn(async move |this, cx| {
            this.update(cx, |this, cx| {
                this.preview.update(cx, |preview, _| preview.forget());
                if !this.hits.is_empty() {
                    // Past the last row, `ScrollingUtil.ensureSelectionExists` selects the first.
                    this.select(if row < this.hits.len() { row } else { 0 }, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `myReplaceAllButton` (`doOK(false)`): with more than one row in more than one file, after
    /// `ReplaceInProjectManager.showReplaceAllConfirmDialog`; then every usage in the scope, found
    /// again without the popup's limit, is replaced and the popup closes.
    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hits.is_empty() || self.first_pass() {
            return;
        }
        let find = self.field.read(cx).text().to_owned();
        let replacement = self.replacement.read(cx).text().to_owned();
        // `getValidationInfo`; `CommonBundle.getErrorTitle`.
        if let Some((_, Some(search))) = &self.scan
            && let Err(message) = search.validate_replacement(&replacement)
        {
            return jolt_editor::replacement::show_error("Error", message, window, cx);
        }
        if self.hits.len() > 1 && self.files_count != "1" {
            let this = cx.weak_entity();
            let (usages, files) = (self.usages_count.to_string(), self.files_count.to_string());
            confirm_replace_all(&usages, &find, &files, &replacement, window, cx, move |cx| {
                this.update(cx, |this, cx| this.do_replace_all(cx)).ok();
            });
            return;
        }
        self.do_replace_all(cx);
    }

    fn do_replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.search_root(cx) else { return };
        let replacement = self.replacement.read(cx).text().to_owned();
        self.remember(cx);
        let search = self.text_search(&root, MatchRows::PerMatch, cx);
        let Some(pattern) = search.pattern.clone() else { return };
        let page = search.page(&self.buffers, usize::MAX, |_| Vec::new(), cx);
        let machine = self.buffers.machine();
        self.job = Some(cx.spawn(async move |this, cx| {
            let (hits, _) = TextSearch::whole_page(page).await;
            let places: Vec<_> = hits.iter().map(Hit::place).collect();
            let plan = |this: &mut Self, cx: &mut Context<Self>| plan_replacements(&places, &this.buffers, pattern, replacement, cx);
            let Ok(planned) = this.update(cx, plan) else { return };
            // Those before a malformed one are replaced.
            let Some(planned) = planned.await else { return };
            let changes = planned.files.into_iter().map(|file| FileChange::of(&machine, file)).collect();
            this.update(cx, |_, cx| cx.emit(FindEvent::Replace(changes, true))).ok();
        }));
    }

    fn open(&self, cx: &mut Context<Self>) {
        // `getSelectedUsages` goes from the last selected row to the first.
        let usages: Vec<_> = self.selected_hits().rev().map(|hit| ((*hit.path).clone(), hit.start, hit.end)).collect();
        if !usages.is_empty() {
            self.remember(cx);
            cx.emit(FindEvent::Open(usages));
        }
    }

    /// The order Tab goes in (`FindPopupPanel`'s `focusOrder`). The scope's toggles, the header's buttons, the "..." buttons and the
    /// preview aren't in it.
    fn focus_order(&self, cx: &App) -> FocusOrder {
        let order = FocusOrder::default().then(self.field.focus_handle(cx), true).then(self.replacement.focus_handle(cx), self.replace);
        let options = self.option_buttons.iter().zip([true, true, true, self.replace]);
        let order = options.fold(order, |order, (button, shows)| order.then(button.clone(), shows)).then(self.mask_box.clone(), true);
        let details = match self.scope {
            Scope::Project => None,
            Scope::Module => Some(&self.module),
            Scope::Directory => Some(&self.directory),
            Scope::Custom => Some(&self.custom_scope),
        };
        let order = details.into_iter().fold(order, |order, combo| order.then(combo.focus_handle(cx), true));
        order
            .then(self.mask.focus_handle(cx), self.mask_on)
            .then(self.new_tab_box.clone(), true)
            .then(self.open_button.clone(), self.valid)
            .then(self.replace_all_button.clone(), self.replace && self.has_results)
            .then(self.replace_button.clone(), self.replace && self.can_replace())
    }

    /// Whether Replace has something to replace.
    fn can_replace(&self) -> bool {
        !self.hits.is_empty() && !self.first_pass() && !self.selection.is_empty()
    }

    /// `MySelectScopeToggleAction`: the focus goes to the search field, unless one of the fields has it (`updateScopeDetailsPanel`).
    fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        if ![&self.field, &self.replacement].iter().any(|field| field.read(cx).is_focused(window)) {
            TextField::focus(&self.field, window, cx);
        }
        self.search(cx);
    }

    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEscape" => cx.emit(FindEvent::Close),
            // `SearchTextArea.getNewLineKeystroke`.
            "EditorCompleteStatement" => {
                let field = if self.replacement.read(cx).is_focused(window) { &self.replacement } else { &self.field };
                field.update(cx, |field, cx| field.insert_break(cx));
            }
            // `MyEnterAction`: in the replace state, the Replace button.
            "EditorEnter" if self.replace => self.replace_selected(window, cx),
            "EditorTab" => self.focus_order(cx).go(true, window, cx),
            "EditorUnindentSelection" => self.focus_order(cx).go(false, window, cx),
            "EditorEnter" => self.open(cx),
            "FindNext" => self.select_beside("selectNextRow", cx),
            "FindPrevious" => self.select_beside("selectPreviousRow", cx),
            // `ScrollingUtil.installActions` on a text component leaves out the home and end keys.
            "EditorUp" | "EditorDown" | "EditorPageUp" | "EditorPageDown" => {
                if let Some(action) = list_selection::scrolling_action(&action.id) {
                    self.perform_table_action(action, cx);
                }
            }
            // Another action of the same key, such as Enter's `NextTemplateVariable`, leaves it to the next one.
            _ => cx.propagate(),
        }
    }

    /// The results' `FindInFiles.Results.ContextMenu`: Copy Path/Reference, whose popup shows under
    /// the selected row (`guessBestPopupLocation`). Without a selected file the group has nothing
    /// to copy, and no menu shows.
    fn show_results_menu(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // `getSelectedUsages` goes from the last selected row to the first; `getElementsToCopy`
        // takes each file once.
        let mut files: Vec<MachinePathBuf> = Vec::new();
        for hit in self.selected_hits().rev() {
            if !files.contains(&hit.path) {
                files.push((*hit.path).clone());
            }
        }
        if files.is_empty() {
            return;
        }
        let entries =
            jolt_ui::popup_menu::present(jolt_ui::popup_menu::ActionGroups::entries("FindInFiles.Results.ContextMenu", cx), &|item| {
                // `CopyReferencePopup` performs itself.
                item.submenu = None;
                item.set_enabled(true);
                true
            });
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.history,
            entries,
            position,
            move |this, _, window, cx| {
                let position = this.table.update(cx, |table, cx| table.popup_location(cx)).unwrap_or(position);
                let root = this.root.clone();
                crate::context_menus::show_copy_reference(this, |this| &mut this.history, &files, root, None, position, window, cx);
            },
            window,
            cx,
        );
    }

    /// A text area's rows, in a viewport `viewport` wide.
    fn text_rows(
        field: &TextField,
        style: jolt_ui::search_text_area::Style,
        viewport: f32,
        window: &Window,
        cx: &gpui::App,
    ) -> jolt_ui::search_text_area::Rows {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, theme.ui_font_size, window));
        let line = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let widest = field.text().split('\n').map(width).fold(0., f32::max);
        jolt_ui::search_text_area::Rows::new(field, style, line, widest, viewport, cx)
    }

    /// `mySearchTextArea` (index 0) or `myReplaceTextArea` (1), in the border
    /// `configureTextAreaComponent` gives them (5, 3): the history button, the clear and new line
    /// buttons, then the extra actions (`setExtraActions`): Match case, Words and Regex for the
    /// search, Preserve case for the replacement.
    fn show_history(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let field = if index == 0 { self.field.clone() } else { self.replacement.clone() };
        let area = self.areas[index].get();
        jolt_editor::FindHistory::show(self, |this| &mut this.history, self.project, index, field, area, window, cx);
    }

    fn text_area(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> jolt_ui::search_text_area::SearchTextArea {
        use jolt_ui::search_text_area::SearchTextArea;
        let editor = if index == 0 { self.field.clone() } else { self.replacement.clone() };
        let (frame, style) = (FIELD_FRAME, FIELD_STYLE);
        let history = ActionButton::new(("find-history", index), "expui/inline/searchHistory.svg")
            .help(jolt_ui::search_text_area::history_tooltip(index == 0, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.show_history(index, window, cx)));
        let break_field = editor.clone();
        let new_line = ActionButton::new(("find-new-line", index), "expui/inline/newLine.svg")
            .help(jolt_ui::search_text_area::new_line_tooltip(cx))
            .on_click(move |_, _, cx| break_field.update(cx, |field, cx| field.insert_break(cx)));
        let clear = (!editor.read(cx).text().is_empty())
            .then(|| SearchTextArea::clear_button(if index == 0 { "find-clear" } else { "replace-clear" }, editor.clone()));
        let width = Self::panel_width(window, cx) - 2. * TEXT_AREA_WRAPPER.1;
        let viewport = SearchTextArea::viewport_width(frame, style, width, clear.is_some(), if index == 0 { 3 } else { 1 });
        let rows = Self::text_rows(editor.read(cx), style, viewport, window, cx);
        let mut area = SearchTextArea::new(
            if index == 0 { "find-field" } else { "replace-field" },
            editor,
            frame,
            style,
            SearchTextArea::button(history),
            SearchTextArea::button(new_line),
        )
        .rows(rows)
        .place(self.areas[index].clone())
        .clear(clear);
        let options: &[(&str, &str, fn(&mut SearchOptions) -> &mut bool)] = if index == 0 {
            &[
                ("expui/inline/matchCase.svg", "find.popup.case.sensitive", |o| &mut o.case_sensitive),
                ("expui/inline/exactWords.svg", "find.whole.words", |o| &mut o.whole_words),
                ("expui/inline/regex.svg", "find.regex", |o| &mut o.regex),
            ]
        } else {
            &[("expui/inline/preserveCase.svg", "find.options.replace.preserve.case", |o| &mut o.preserve_case)]
        };
        for (i, &(icon, key, option)) in options.iter().enumerate() {
            let active = *option(&mut self.options.clone());
            let i = index * 3 + i;
            // The help for regular expressions shows over the field (`FindPopupPanel`).
            let help = jolt_ui::search_text_area::option_tooltip(key, Some(&self.areas[index]), cx);
            let button = SearchTextArea::option_button(("find-option", i), icon, key, active, &self.option_buttons[i], cx).help(help);
            area = area.extra(button.on_click(cx.listener(move |this, _, _, cx| {
                let value = option(&mut this.options);
                *value = !*value;
                this.search(cx);
            })));
        }
        area
    }

    /// The shortcuts registered on the panel: each search option's mnemonic
    /// (`ActionUtil.getMnemonicAsShortcut`, `KeymapUtil.getShortcutsForMnemonicCode`: Control
    /// and Option, or Option alone, with the letter on macOS; Alt elsewhere), each scope toggle's
    /// (`ActionButtonWithText.updateMnemonic`: Control and Option on macOS, Alt elsewhere),
    /// `REPLACE_ALL` (Shift, Alt and Enter) and `RESET_FILTERS` (Shift, Alt and Backspace).
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // An open menu or popup takes the keys.
        if self.history.is_open() {
            return;
        }
        let stroke = &event.keystroke;
        // `MyEnterAction.update`: off in an editor, the preview's.
        let in_preview = self.preview.read(cx).is_focused(window, cx);
        let handled = match stroke.key.as_str() {
            // Escape is registered on the root pane and Enter (`MyEnterAction`) on the panel, for
            // whatever has the focus, such as a button; the text fields' come as actions
            // (`perform`).
            "escape" if !stroke.modifiers.modified() => {
                cx.emit(FindEvent::Close);
                true
            }
            // The text fields' come as actions, like those of the preview, which types a tab.
            "tab" if !in_preview && (!stroke.modifiers.modified() || stroke.modifiers == gpui::Modifiers::shift()) => {
                self.focus_order(cx).go(!stroke.modifiers.shift, window, cx);
                true
            }
            "enter" if !stroke.modifiers.modified() && !in_preview => {
                if self.replace {
                    self.replace_selected(window, cx)
                } else {
                    self.open(cx)
                }
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// Runs the panel's shortcut for `stroke`, if it has one.
    fn custom_shortcut(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if jolt_ui::popup_menu::ActionKeystrokes::matches(SHOW_FILTER_POPUP, stroke, cx) {
            self.show_filter_popup(window, cx);
            return true;
        }
        let field = [&self.field, &self.replacement].iter().position(|field| field.read(cx).is_focused(window));
        if let Some(index) = field.filter(|_| jolt_ui::popup_menu::ActionKeystrokes::matches("ShowSearchHistory", stroke, cx)) {
            self.show_history(index, window, cx);
            return true;
        }
        // `FindUIHelper.registerAction`: the popup turns into the other one, or stays.
        for (action, replace) in [("ReplaceInPath", true), ("FindInPath", false)] {
            if jolt_ui::popup_menu::ActionKeystrokes::matches(action, stroke, cx) {
                cx.emit(FindEvent::Mode(replace));
                return true;
            }
        }
        let modifiers = &stroke.modifiers;
        let key = stroke.key.as_str();
        // `ENTER_WITH_MODIFIERS`: Command on macOS, Control elsewhere.
        if key == "enter" && modifiers.secondary(cx) && modifiers.number_of_modifiers() == 1 {
            self.open_in_find_window(window, cx);
            return true;
        }
        if modifiers.alt && modifiers.shift && !modifiers.control && !modifiers.platform {
            match key {
                "enter" if self.replace => self.replace_all(window, cx),
                "backspace" => self.reset_all_filters(cx),
                _ => return false,
            }
            return true;
        }
        if !modifiers.alt || modifiers.shift || modifiers.platform {
            return false;
        }
        // `KeymapUtil.getShortcutsForMnemonicCode` and `MnemonicWrapper`: Alt, on macOS with
        // Control too.
        if modifiers.control && !cfg!(target_os = "macos") {
            return false;
        }
        let option = match key {
            "c" => Some(&mut self.options.case_sensitive),
            "w" => Some(&mut self.options.whole_words),
            "x" => Some(&mut self.options.regex),
            "e" => Some(&mut self.options.preserve_case),
            _ => None,
        };
        if let Some(option) = option {
            *option = !*option;
            // `MySwitchStateToggleAction.setSelected`: `scheduleResultsUpdate`.
            self.search(cx);
            return true;
        }
        let scope = Scope::ALL.into_iter().find(|(_, label)| {
            label.find('&').and_then(|i| label[i + 1..].chars().next()).is_some_and(|c| c.to_ascii_lowercase().to_string() == key)
        });
        if let Some((scope, _)) = scope {
            self.set_scope(scope, window, cx);
            return true;
        }
        // `MyRecursiveDirectoryAction`'s, registered on the panel: also with the card hidden. On
        // macOS it is on Control+Option alone.
        if key == "y" && (modifiers.control || !cfg!(target_os = "macos")) {
            self.toggle_recursive(cx);
            return true;
        }
        false
    }

    /// `cbFileFilter`'s item listener: the mask's field takes the focus, or gives it back.
    fn set_mask_on(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.mask_on = on;
        self.mask.update(cx, |combo, cx| combo.set_enabled(on, cx));
        match (on, self.mask.read(cx).editor().cloned()) {
            (true, Some(editor)) => TextField::focus(&editor, window, cx),
            _ => TextField::focus(&self.field, window, cx),
        }
        self.search(cx);
    }

    fn set_new_tab(&mut self, on: bool, cx: &mut Context<Self>) {
        self.new_tab = on;
        cx.default_global::<FilesSettings>().new_tab = on;
        cx.notify();
    }

    /// `FindPopupDirectoryChooser`'s row: the combo box, which takes the room left, its browse
    /// button and the toolbar with the Recursive toggle, in `width`.
    fn directory_card(&self, width: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let button = jolt_ui::combo_box::height(cx);
        self.directory.update(cx, |combo, _| combo.set_width(width - button - RECURSIVE_TOOLBAR));
        let theme = cx.theme();
        let selected = jolt_ui::current_theme::action_button::pressed_background(theme);
        let shortcut = shortcut_text(&[(cfg!(target_os = "macos"), true, false, false, "y")]);
        let help = jolt_ui::help_tooltip::HelpTooltip::new(RECURSIVELY_HINT).shortcut(Some(shortcut.into()));
        let recursive = ActionButton::new("find-recursive", "expui/general/showAsTree.svg")
            .pushed(self.recursive, selected, gpui::transparent_black())
            .help(help)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_recursive(cx)));
        div()
            .flex()
            .items_center()
            .child(div().relative().child(self.directory.clone()).child(track(&self.validator.directory)))
            .child(
                jolt_ui::button::Button::browse("find-directory-browse")
                    .focusable(false)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_directory(window, cx))),
            )
            .child(div().flex_none().p(px(TOOLBAR_INSETS)).child(recursive))
            .into_any_element()
    }

    /// `resetAllFilters`: the file mask off and the search options cleared.
    fn reset_all_filters(&mut self, cx: &mut Context<Self>) {
        self.mask_on = false;
        self.mask.update(cx, |combo, cx| combo.set_enabled(false, cx));
        self.options.case_sensitive = false;
        self.options.whole_words = false;
        self.options.regex = false;
        self.options.context = SearchContext::Any;
        self.search(cx);
    }

    /// `MyShowFilterPopupAction`: the search contexts under the filter button, the one in use checked.
    fn show_filter_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = jolt_editor::search_context::entries(self.options.context, cx);
        // `AbstractPopup.defaultPointUnderneathOf`, for an `ActionButton`.
        let button = self.filter_button.get();
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: gpui::SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(context) = jolt_editor::search_context::from_entry(&id) {
                this.options.context = context;
                this.search(cx);
            }
        };
        use jolt_ui::popup_menu::ContextMenu;
        ContextMenu::show_list(self, |this| &mut this.history, None, entries, position, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(
            self,
            |this| &mut this.history,
            |this, _, cx| jolt_editor::search_context::entries(this.options.context, cx),
            window,
            cx,
        );
    }

    /// The results (`myPreviewSplitter`, vertical at a third): the table in its scroll pane (an
    /// empty border of 4 at its bottom) over the preview, which shows once there are results.
    fn results(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let table = held(div()).size_full().pb(px(RESULTS_BOTTOM)).child(self.table.clone());
        if !self.has_results {
            return table.into_any_element();
        }
        let rows = table;
        let pane = self.preview_pane(self.selected_hits().next(), cx);
        // FindPopupPanel.myPreviewSplitter
        // The divider in `Separator.color`, its ends kept clear of the text fields' border insets
        // (`setBlindZone` with `ComplexPopup.textFieldBorderInsets`).
        let theme = cx.theme();
        let insets = theme.insets("ComplexPopup.TextField.borderInsets", jolt_theme::Insets::new(0, 12, 0, 12));
        Splitter::new("find-preview-splitter", true, self.proportion, rows, pane)
            .minimum_sizes(results_minimum(true, cx), preview_minimum(cx))
            // `setSplitterProportionKey`.
            .on_moved(|proportion, _| jolt_settings::AppProperties::set(SPLITTER_SERVICE_KEY, proportion.into()))
            .divider_color(theme.color_or("Separator.separatorColor", 0x515151))
            .blind_zone(f32::from(insets.left), f32::from(insets.right))
            .into_any_element()
    }
}

/// Keeps a press on a component from moving the window (`WindowMoveListener` gets only what no
/// component takes).
fn held(div: gpui::Div) -> gpui::Div {
    div.on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

/// FindBundle `find.directory.not.found.error`.
const DIRECTORY_NOT_FOUND: &str = "Directory is not found";
/// FindBundle `find.recursively.hint`.
const RECURSIVELY_HINT: &str = "Search recursively in subdirectories";
/// FindBundle `empty.text.searching`.
const SEARCHING: &str = "Searching…";
/// FindBundle `message.nothingFound`.
const NOTHING_FOUND: &str = "Nothing found";
/// `ComboBox(200)`: the directory chooser's combo box's preferred width.
const DIRECTORY_COMBO_WIDTH: f32 = 200.;
/// `FindPopupHeader`: the title's gap to the info label (`UnscaledGaps(right = 12)`).
const TITLE_RIGHT_GAP: f32 = 12.;
/// The width an empty `CellRendererPane` prefers (AWT's `NullComponentPeer.getMinimumSize`).
const CELL_RENDERER_PANE_WIDTH: f32 = 1.;
/// `wrapTextAreaComponent`: `JBUI.Borders.empty(2, 5)`.
const TEXT_AREA_WRAPPER: (f32, f32) = (2., 5.);
/// The scopes panel's `RowBuilder.gap(26)` between the toolbar and the details.
const SCOPES_GAP: f32 = 26.;
/// The results' scroll pane's `JBUI.Borders.emptyBottom(4)`.
const RESULTS_BOTTOM: f32 = 4.;
/// The bottom panel's gap before a button (`12 - insets.left - insets.right`, at least none).
const BUTTON_GAP_LEFT: f32 = 12.;
/// `myLoadMoreRow`'s `FlowLayout` gap above and below its icon.
const LOADING_ROW_GAP: f32 = 4.;
/// The header's loading icon, empty while nothing loads (`EmptyIcon.ICON_16`).
const LOADING_ICON: f32 = 16.;

/// `JBUI.CurrentTheme.ComplexPopup` and `FindPopup`.
fn header_insets(cx: &App) -> gpui::Edges<gpui::Pixels> {
    cx.theme().insets("ComplexPopup.Header.insets", jolt_theme::Insets::new(13, 20, 11, 15))
}
fn scopes_insets(cx: &App) -> gpui::Edges<gpui::Pixels> {
    cx.theme().insets("FindPopup.scopesPanelInsets", jolt_theme::Insets::new(4, 20, 4, 20))
}
fn bottom_insets(cx: &App) -> gpui::Edges<gpui::Pixels> {
    cx.theme().insets("FindPopup.bottomPanelInsets", jolt_theme::Insets::new(5, 18, 5, 18))
}

impl FindFiles {
    /// The scope toolbar's width: its toggles'.
    fn scope_toolbar_width(window: &Window, cx: &App) -> f32 {
        Scope::ALL.iter().map(|(_, label)| Self::scope_toggle(label, cx).preferred_size(window, cx).0).sum()
    }

    /// One of the scope toolbar's buttons (`createScopeToolbar`: `ActionButtonWithText` in the New UI,
    /// its margins and 4, 2, 4, 2 more, an empty right border of 4, `JBFont.medium()`, set after
    /// `updateUI`), the scope's empty icon taking no room.
    fn scope_toggle(label: &str, cx: &App) -> jolt_ui::ActionButtonWithText {
        let button = jolt_ui::ActionButtonWithText::new(gpui::SharedString::from(format!("find-scope-{label}")), label.replace('&', ""));
        button
            .margins(gpui::Edges { top: 4., right: 6., bottom: 4., left: 6. })
            .border(gpui::Edges { right: 4., ..Default::default() })
            .font_size(cx.theme().ui_font_size - px(1.))
            .when_some(label.find('&'), |button, index| button.mnemonic(index))
    }

    /// `FindPopupHeader`'s row (a UI DSL row with no vertical component gaps): the bold title with
    /// the header's insets as its gaps, the info label, the loading icon in a resizable column,
    /// the File mask check box, the mask combo box, the filter button and the pin, on the title's
    /// baseline (the buttons and the icon centered), from the header's left and right insets.
    fn render_header(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        use jolt_ui::{checkbox::CheckBox, form_layout::DEFAULT_GAP, form_layout::SMALL_GAP};
        let mask_width = self.mask_width(window, cx);
        self.mask.update(cx, |combo, _| combo.set_width(mask_width));
        let theme = cx.theme();
        let insets = header_insets(cx);
        let (top, left, bottom, right) = (f32::from(insets.top), f32::from(insets.left), f32::from(insets.bottom), f32::from(insets.right));
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let bold = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: gpui::FontWeight::BOLD, ..bold };
        let title = if self.replace { "Replace in Files" } else { "Find in Files" };
        let title_width = f32::from(jolt_ui::text_metrics::java_string_width(title, &bold, theme.ui_font_size, window));
        let row_height = top + metrics.height as f32 + bottom;
        let info: gpui::SharedString = self.info.clone().into();
        let regular = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let info_width = f32::from(jolt_ui::text_metrics::java_string_width(&info, &regular, theme.ui_font_size, window));
        let info_x = left + title_width + TITLE_RIGHT_GAP;
        let baseline = top + metrics.ascent as f32;
        let separator = theme.color_or("Separator.separatorColor", 0x393B40);
        let background = theme.color_chain(&["ComplexPopup.Header.background", "Popup.background"], 0x2B2D30);
        // From the right: the pin, the filter button (a small gap), the combo box (a default gap
        // between what is drawn: less its focus room), the check box (a small gap).
        let button = jolt_ui::action_toolbar::MINIMUM_BUTTON_SIZE;
        let pin_x = width - right - button;
        let filter_x = pin_x - SMALL_GAP - button;
        let combo_padding = jolt_ui::combo_box::INSETS;
        let mask_x = filter_x - DEFAULT_GAP + combo_padding - mask_width;
        let check_width = CheckBox::width(FILE_MASK, window, cx);
        let check_x = mask_x + combo_padding - SMALL_GAP - check_width;
        let button_y = ((row_height - button) / 2.).floor();
        let mask_toggle = cx.listener(|this, on: &bool, window, cx| this.set_mask_on(*on, window, cx));
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(row_height + 1.))
            .bg(background)
            .border_b_1()
            .border_color(separator)
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(baseline) - px(metrics.ascent as f32) + metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(foreground)
                    .child(title),
            )
            // The info label: the matches and files found (FindBundle `message.matches.in.files`),
            // in `JBUI.CurrentTheme.ContextHelp.FOREGROUND`.
            .child(
                div()
                    .absolute()
                    .left(px(info_x))
                    .top(px(baseline) - px(metrics.ascent as f32) + metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.infoForeground", 0x8C8C8C))
                    .child(info.clone()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(info_x + info_width + SMALL_GAP))
                    .top(px(((row_height - LOADING_ICON) / 2.).floor()))
                    .size(px(LOADING_ICON))
                    .when(matches!(self.pass, Pass::First | Pass::Adding | Pass::More), |icon| icon.child(self.loading_icon.clone())),
            )
            .child(
                held(div()).absolute().left(px(check_x)).top(px(baseline - jolt_ui::checkbox::BASELINE as f32)).child(
                    CheckBox::new("find-mask", FILE_MASK, self.mask_on)
                        .focus_handle(self.mask_box.clone())
                        .on_toggle(move |on, window, cx| mask_toggle(&on, window, cx)),
                ),
            )
            .child(
                held(div())
                    .absolute()
                    .left(px(mask_x))
                    .top(px(baseline - jolt_ui::form_layout::field_baseline(cx) as f32))
                    .w(px(mask_width))
                    .child(self.mask.clone())
                    .child(track(&self.validator.mask)),
            )
            .child(
                held(div())
                    .absolute()
                    .left(px(filter_x))
                    .top(px(button_y))
                    // `ActionButton`s at `DEFAULT_MINIMUM_BUTTON_SIZE`.
                    .child(
                        ActionButton::new("find-filter", "expui/general/filter.svg")
                            .size(px(button))
                            .live(self.options.context != SearchContext::Any, cx)
                            .help(
                                jolt_ui::help_tooltip::HelpTooltip::new(find_message("find.popup.show.filter.popup", cx))
                                    .shortcut(jolt_ui::popup_menu::ActionShortcuts::text(SHOW_FILTER_POPUP, cx)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.show_filter_popup(window, cx))),
                    )
                    .child(
                        gpui::canvas(
                            {
                                let bounds = self.filter_button.clone();
                                move |area, _, _| bounds.set(area)
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            )
            .child(held(div()).absolute().left(px(pin_x)).top(px(button_y)).child(
                ActionButton::new("find-pin", "expui/general/pin.svg").size(px(button)).on_click(cx.listener(|this, _, _, cx| {
                    this.pinned = !this.pinned;
                    cx.notify();
                })),
            ))
            .into_any_element()
    }

    /// `createFileFilter`'s preferred width: its parts' (the editor and the arrow button) or the
    /// selected item's text and the button, the larger, a letter "m" more and the insets, between
    /// 80 and 500.
    fn mask_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, theme.ui_font_size, window));
        let text = self.mask.read(cx).selected_text(cx);
        // `FindPopupHeader.createFileFilter`'s `getPreferredSize` sums its children's preferred
        // widths: the arrow button (`getArrowButtonPreferredSize`: the arrow area and the right
        // inset), the editor (`BorderlessTextField`: its text and the caret's pixel,
        // `BasicTextUI`), and the hidden `CellRendererPane`, which an empty lightweight container
        // sizes at its peer's minimum (`NullComponentPeer.getMinimumSize`, 1 by 1).
        let button = theme.int("Component.arrowAreaWidth", 23) as f32 + jolt_ui::combo_box::INSETS;
        let editor = width(&text) + 1.;
        let parts = editor + button + CELL_RENDERER_PANE_WIDTH;
        (parts.max(width(&text) + button) + width("m") + 2. * jolt_ui::combo_box::INSETS).clamp(80., 500.)
    }
}

/// `FindPopupScopeUIImpl`: the module combo box's width, `as ScopeChooser`'s.
pub(crate) const SCOPE_COMBO_WIDTH: f32 = 300.;
/// `ScopeChooserCombo.getMinimumSize`.
pub(crate) const SCOPE_MIN_WIDTH: f32 = 200.;
/// `mySearchComponent.setColumns(25)`.
const SEARCH_COLUMNS: f32 = 25.;
/// The scope chooser's browse button and the directory chooser's (`FixedSizeButton`, as tall as
/// its combo box, square), and the directory chooser's Recursive toolbar (a 26 by 24 button in
/// the toolbar's 3 pixel insets).
const RECURSIVE_TOOLBAR: f32 = 26. + 2. * TOOLBAR_INSETS;
const TOOLBAR_INSETS: f32 = 3.;
/// `showUI`: the room for the header's hidden loading icon, and the popup's place from the
/// frame's top (135 with the navigation bar, `UISettings.showNavigationBar`, on by default).
const LOADING_ICON_ROOM: f32 = 24.;
const TOP_OFFSET: f32 = 135.;

/// The results' scroll pane's minimum height (`getPreferredScrollableViewportSize`:
/// `1 + getRowHeight() * 4`), the rows' height without any being the label font's.
fn results_minimum(rows: bool, cx: &App) -> f32 {
    let theme = cx.theme();
    let row = if rows {
        f32::from(jolt_ui::current_theme::list::row_height(theme))
    } else {
        jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32
    };
    1. + row * 4.
}

/// The preview's minimum height: its title's, the editor having none.
fn preview_minimum(cx: &App) -> f32 {
    let [top, _, bottom, _] = PREVIEW_TITLE_INSETS;
    top + jolt_ui::colored_text::ColoredCell::preferred_height(cx) + bottom
}

impl FindFiles {
    /// The panel's preferred size as `showUI` finds it: the table is empty and the scope toolbar
    /// has no buttons yet.
    fn unshown_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        self.panel_size(0., false, true, window, cx)
    }

    /// The dialog's minimum size (`DialogRootPane.validate`), its border of 1 included.
    /// `previewed` is whether the preview shows.
    fn minimum_size(&self, previewed: bool, window: &Window, cx: &App) -> gpui::Size<f32> {
        let toolbar = Self::scope_toolbar_width(window, cx);
        self.panel_size(toolbar, !self.hits.is_empty(), previewed, window, cx) + gpui::size(2., 2.)
    }

    /// The panel's size (`MigLayout`): its rows' widest and their heights, with the results'
    /// splitter at its minimum. `toolbar` is the scope toolbar's width.
    fn panel_size(&self, toolbar: f32, rows: bool, previewed: bool, window: &Window, cx: &App) -> gpui::Size<f32> {
        use jolt_ui::{button::Button, checkbox::CheckBox, form_layout::DEFAULT_GAP, form_layout::SMALL_GAP};
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: gpui::FontWeight::BOLD, ..font.clone() };
        let width =
            |text: &str, font: &gpui::Font| f32::from(jolt_ui::text_metrics::java_string_width(text, font, theme.ui_font_size, window));
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let header = header_insets(cx);
        let title = if self.replace { "Replace in Files" } else { "Find in Files" };
        let (check_left, _, _, check_right) = (jolt_ui::checkbox::INSETS.1, 0., 0., jolt_ui::checkbox::INSETS.3);
        let padding = jolt_ui::combo_box::INSETS;
        let button = jolt_ui::action_toolbar::MINIMUM_BUTTON_SIZE;
        let header_width = f32::from(header.left) + width(title, &bold) + TITLE_RIGHT_GAP + SMALL_GAP + LOADING_ICON + DEFAULT_GAP
            - check_left
            + CheckBox::width(FILE_MASK, window, cx)
            + SMALL_GAP
            - check_right
            - padding
            + self.mask_width(window, cx)
            + DEFAULT_GAP
            - padding
            + button
            + SMALL_GAP
            + button
            + f32::from(header.right);
        let header_height = f32::from(header.top + header.bottom) + metrics.height as f32 + 1.;
        let (wrap_y, wrap_x) = TEXT_AREA_WRAPPER;
        let frame = jolt_ui::search_text_area::Frame { top: 5., left: 3., bottom: 5., right: 3. };
        let style = jolt_ui::search_text_area::Style {
            islands: false,
            border: jolt_ui::search_text_area::FieldBorder::SearchArea,
            reserve_clear: true,
            new_line: true,
        };
        let search_width =
            jolt_ui::search_text_area::SearchTextArea::preferred_width(frame, style, SEARCH_COLUMNS * width("m", &font), false, 3)
                + 2. * wrap_x;
        let area_height = |field: &Entity<TextField>| {
            // Its viewport isn't laid out yet.
            let rows = Self::text_rows(field.read(cx), style, f32::MAX, window, cx);
            2. * wrap_y + jolt_ui::search_text_area::SearchTextArea::height_with_rows(frame, style, rows)
        };
        let scopes = scopes_insets(cx);
        let button = jolt_ui::combo_box::height(cx);
        let cards = (DIRECTORY_COMBO_WIDTH + button + RECURSIVE_TOOLBAR).max(SCOPE_COMBO_WIDTH).max(SCOPE_COMBO_WIDTH + button);
        let scopes_width = f32::from(scopes.left + scopes.right) + toolbar + SCOPES_GAP + cards;
        let scopes_height = f32::from(scopes.top + scopes.bottom) + jolt_ui::combo_box::height(cx);
        let bottom = bottom_insets(cx);
        let gap = (BUTTON_GAP_LEFT - 2. * jolt_ui::button::INSETS).max(0.);
        let mut bottom_width = f32::from(bottom.left + bottom.right)
            + CheckBox::width(NEW_TAB, window, cx)
            + width(&ok_hint_text(), &font)
            + gap
            + Button::width("Open in Find Window", window, cx);
        if self.replace {
            bottom_width += gap + Button::width(REPLACE_ALL, window, cx) + gap + Button::width(&replace_selected_text(0), window, cx);
        }
        let bottom_height = f32::from(bottom.top + bottom.bottom) + jolt_ui::button::height(cx);
        let mut results = results_minimum(rows, cx);
        if previewed {
            // `Splitter.getMinimumSize`: and the divider and the preview.
            results += 1. + preview_minimum(cx);
        }
        gpui::size(
            header_width.max(search_width).max(scopes_width).max(bottom_width),
            // The replace area's wrapper, the area hidden in the find state.
            header_height
                + area_height(&self.field)
                + if self.replace { area_height(&self.replacement) } else { 2. * wrap_y }
                + scopes_height
                + results
                + bottom_height,
        )
    }
}

/// `FindPopupPanel.showUI`: the popup in an undecorated window of its own (a modeless
/// `DialogWrapper`, its root's `PopupBorder`, rounded), as wide as the panel and the loading
/// icon's room by 1.15 and twice as tall by 1.5, the panel centered across the frame 135 pixels
/// from its top; it closes when its window loses the focus, unless pinned (`closeIfPossible`).
pub(super) fn show(popup: Entity<FindFiles>, parent: &mut Window, cx: &mut App) -> gpui::Task<Option<gpui::AnyWindowHandle>> {
    let preferred = popup.read(cx).unshown_size(parent, cx);
    let minimum = popup.read(cx).minimum_size(true, parent, cx);
    popup.update(cx, |popup, _| popup.minimum = minimum);
    let (display, mut bounds) = match jolt_settings::window_state::restore(&popup.read(cx).root, SERVICE_KEY, parent, cx) {
        Some((display, mut bounds)) => {
            // On macOS a size below the minimum gives way to the one `showUI` made the window:
            // `Window.setMinimumSize` compares `getSize`, the saved size (`MacDirtySizeHack`), but
            // grows from `getHeight`, the window's own.
            if cfg!(target_os = "macos") && (bounds.size.width < px(minimum.width) || bounds.size.height < px(minimum.height)) {
                let shown = gpui::size(preferred.width + LOADING_ICON_ROOM, preferred.height * 2.);
                bounds.size = bounds.size.max(&shown.map(px));
            }
            (Some(display), bounds)
        }
        None => {
            let size = gpui::size(((preferred.width + LOADING_ICON_ROOM) * 1.15).trunc(), (preferred.height * 2. * 1.5).trunc());
            let frame = parent.bounds();
            let x = ((f32::from(frame.size.width) - preferred.width) / 2.).trunc();
            let display = parent.display(cx).map(|display| display.id());
            (display, gpui::Bounds::new(frame.origin + gpui::point(px(x), px(TOP_OFFSET)), size.map(px)))
        }
    };
    // `DialogWrapperPeerImpl.MyDialog.show`: no smaller than its minimum size, on the screen.
    bounds.size = bounds.size.max(&minimum.map(px));
    if let Some(screen) = display.and_then(|id| cx.find_display(id)).or_else(|| cx.primary_display()) {
        let screen = screen.visible_bounds();
        jolt_ui::help_tooltip::move_to_fit(&mut bounds, screen);
        bounds.size = bounds.size.min(&screen.size);
    }
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        display_id: display,
        // `myDialog.setUndecorated(true)`.
        titlebar: None,
        window_decorations: Some(gpui::WindowDecorations::Client),
        focus: true,
        // A dialog the frame owns: a normal window, which the frame's activation orders above it.
        kind: jolt_ui::owned_window::kind(),
        is_movable: false,
        // The window manager resizes it on Linux (`window_mouse`).
        is_resizable: cfg!(target_os = "linux"),
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        window_min_size: Some(gpui::size(px(minimum.width), px(minimum.height))),
        ..Default::default()
    };
    let root = popup.clone();
    let task = cx.open_window(options, move |window, cx| {
        jolt_ui::owned_window::decorate_window_header(window, cx);
        // `WindowRoundedCornersManager.configure(myDialog)` rounds the window; the root's
        // `PopupBorder` draws the border inside it.
        jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, None, cx);
        root.update(cx, |_, cx| {
            // `setOnDeactivationAction(closeIfPossible)`: closes when another of the app's
            // windows takes the focus, unless pinned; `canBeClosed` keeps it while the app itself
            // is inactive. Which window is active is known once the activation settles.
            let own = window.window_handle();
            cx.observe_window_activation(window, move |this, window, cx| {
                if window.is_window_active() || this.pinned {
                    return;
                }
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    this.update(cx, |this, cx| {
                        // A modal dialog over the popup (Replace All's question) isn't leaving it.
                        let modal = jolt_ui::dialog::modal_dialogs() > 0;
                        // `hideAllPopups`: a list that is open closes first.
                        let listing =
                            this.history.is_open() || [&this.module, &this.custom_scope].iter().any(|combo| combo.read(cx).is_open());
                        if !this.pinned && !this.choosing && !listing && !modal && cx.active_window().is_some_and(|active| active != own) {
                            cx.emit(FindEvent::Close);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let field = root.read(cx).field.clone();
        TextField::focus(&field, window, cx);
        root
    });
    cx.spawn(async move |_| task.await.ok().map(Into::into))
}

/// Closes the popup's window, whose frame is `frame`, remembering its place and size
/// (`saveSettings`).
pub(super) fn close(root: &jolt_util::machine_path::MachinePath, handle: gpui::AnyWindowHandle, frame: &Window, cx: &mut App) {
    handle
        .update(cx, |_, window, cx| {
            jolt_settings::window_state::store(root, SERVICE_KEY, window, frame, cx);
            window.remove_window();
        })
        .ok();
}

impl Render for FindFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        use jolt_ui::{button::Button, checkbox::CheckBox};
        let width = Self::panel_width(window, cx);
        let header = self.render_header(width, window, cx);
        let blocker = jolt_ui::dialog::input_blocker(window, cx);
        let replacement = self.preview_replacement(cx);
        self.preview.update(cx, |preview, cx| preview.set_replacement(replacement, cx));
        // `DialogRootPane.validate` follows the content's minimum size.
        let minimum = self.minimum_size(self.has_results, window, cx);
        if minimum != self.minimum {
            self.minimum = minimum;
            window.defer(cx, move |window, cx| jolt_ui::window_mouse::grow_to(minimum, window, cx));
        }
        let results = self.results(cx);
        let field = self.text_area(0, window, cx);
        let replace_field = self.replace.then(|| self.text_area(1, window, cx));
        let has_hits = !self.hits.is_empty() && !self.first_pass();
        let valid = self.valid;
        self.show_validation(window, cx);
        self.focus_order(cx).leave_disabled(window, cx);
        // `myReplaceAllButton`, its tooltip `REPLACE_ALL`'s keystroke.
        let replace_all = self.replace.then(|| {
            let button = div().id("replace-all-tip").child(
                Button::new("replace-all", REPLACE_ALL)
                    .focus_handle(self.replace_all_button.clone())
                    .enabled(self.has_results)
                    .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
            );
            jolt_ui::help_tooltip::HelpTooltip::new(replace_all_text()).install_on(button, "replace-all-tip", window, cx)
        });
        let directory_card = (self.scope == Scope::Directory).then(|| {
            // The panel, inside the root's border, less the scopes panel's other parts.
            let insets = scopes_insets(cx);
            let panel = Self::panel_width(window, cx);
            let width = panel - f32::from(insets.left + insets.right) - Self::scope_toolbar_width(window, cx) - SCOPES_GAP;
            self.directory_card(width, cx)
        });
        let theme = cx.theme();
        let bg = theme.color_or("Popup.background", 0x26282C);
        let (wrap_y, wrap_x) = TEXT_AREA_WRAPPER;
        // The scopes panel (`RowBuilder`: the toolbar, 26, the details' card).
        let scope_insets = scopes_insets(cx);
        let toolbar_height = Self::scope_toggle("", cx).preferred_size(window, cx).1;
        let toolbar_top = ((jolt_ui::combo_box::height(cx) - toolbar_height) / 2.).floor();
        let toggles = Scope::ALL.into_iter().map(|(scope, label)| {
            Self::scope_toggle(label, cx).selected(self.scope == scope).on_click(cx.listener(move |this, _, window, cx| {
                this.set_scope(scope, window, cx);
            }))
        });
        let details = match self.scope {
            Scope::Project => None,
            Scope::Module => Some(div().flex().child(self.module.clone()).into_any_element()),
            Scope::Directory => directory_card,
            Scope::Custom => Some(
                div()
                    .flex()
                    .child(self.custom_scope.clone())
                    // It opens the Scopes settings (`EditScopesDialog`), which Jolt doesn't have.
                    .child(Button::browse("find-scope-browse").focusable(false).unported())
                    .into_any_element(),
            ),
        };
        let scopes = div()
            .flex()
            .flex_none()
            .items_center()
            .pt(scope_insets.top)
            .pb(scope_insets.bottom)
            .pl(scope_insets.left)
            .pr(scope_insets.right)
            .h(px(f32::from(scope_insets.top + scope_insets.bottom) + jolt_ui::combo_box::height(cx)))
            // `RowBuilder`'s cells are `VerticalAlign.CENTER` in a `GridLayout`: offset by half the
            // room left, in whole pixels.
            .child(held(div()).flex().flex_none().self_start().mt(px(toolbar_top)).children(toggles))
            .child(div().w(px(SCOPES_GAP)).flex_none())
            .child(div().flex_1().min_w_0().flex().children(details.map(|details| held(div()).child(details))));
        // The bottom panel (`MigLayout`): the check box, the navigation hint, glue, the OK hint and
        // the buttons, each `BUTTON_GAP_LEFT` less its insets after what precedes it.
        let bottom = bottom_insets(cx);
        let gap = (BUTTON_GAP_LEFT - 2. * jolt_ui::button::INSETS).max(0.);
        let disabled = theme.color_or("Label.disabledForeground", 0x6F737A);
        // MigLayout centers a component in its row by its whole-pixel offset, rounded
        // (`Math.round`); the row is as tall as the buttons.
        let row = jolt_ui::button::height(cx);
        let offset = |height: f32| ((row - height) / 2. + 0.5).floor();
        // The OK hint is a `JBLabel` as tall as its font, its text on the label's baseline.
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let hint_top = px(offset(metrics.height as f32)) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height));
        let centered = |height: f32| div().flex_none().self_start().mt(px(offset(height)));
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .pt(bottom.top)
            .pb(bottom.bottom)
            .pl(bottom.left)
            .pr(bottom.right)
            .bg(theme.color_chain(&["Popup.Advertiser.background", "SearchEverywhere.Advertiser.background"], 0x26282C))
            .child(held(centered(jolt_ui::checkbox::HEIGHT)).child(
                CheckBox::new("find-new-tab", NEW_TAB, self.new_tab).focus_handle(self.new_tab_box.clone()).on_toggle({
                    let this = cx.weak_entity();
                    move |on, _, cx| {
                        this.update(cx, |this, cx| this.set_new_tab(on, cx)).ok();
                    }
                }),
            ))
            .children(navigation_hint_text(self.field.read(cx).text(), cx).map(|hint| {
                // A label in the small font (`JBUI.Fonts.smallFont`, `UIUtil.getFontSize`).
                let size = (theme.ui_font_size - px(2.)).max(px(11.));
                let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
                let top = px(offset(metrics.height as f32)) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height));
                div()
                    .flex_none()
                    .self_start()
                    .ml(px(gap))
                    .mt(top)
                    .text_size(size)
                    .line_height(metrics.line_height())
                    .text_color(disabled)
                    .child(hint)
            }))
            .child(div().flex_1())
            .child(
                div().flex_none().self_start().mt(hint_top).line_height(metrics.line_height()).text_color(disabled).child(ok_hint_text()),
            )
            .child(div().w(px(gap)))
            .child(
                held(div()).child(
                    Button::new("find-open-window", "Open in Find Window")
                        .focus_handle(self.open_button.clone())
                        .enabled(valid)
                        .on_click(cx.listener(|this, _, window, cx| this.open_in_find_window(window, cx))),
                ),
            )
            .when_some(replace_all, |d, replace_all| {
                // `myReplaceSelectedButton`, the root pane's default button in the replace state.
                d.child(div().w(px(gap))).child(held(div()).child(replace_all)).child(div().w(px(gap))).child(
                    held(div()).child(
                        Button::new("replace-one", replace_selected_text(if has_hits { self.selection.len() } else { 0 }))
                            .focus_handle(self.replace_button.clone())
                            .default_button(true)
                            .enabled(self.can_replace())
                            .on_click(cx.listener(|this, _, window, cx| this.replace_selected(window, cx))),
                    ),
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .when_some(jolt_ui::popup_window::root_border(cx), |root, border| root.border_1().border_color(border))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .on_action(cx.listener(Self::perform))
            .capture_key_down(cx.listener(Self::key_down))
            .relative()
            // `new WindowMoveListener(this).installTo(header.panel).installTo(this)`.
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| this.dismiss_validation(event.position, cx)))
            .on_any_mouse_down(cx.listener(|this, event, window, cx| {
                this.mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx));
            }))
            .child(header)
            .child(div().flex_none().px(px(wrap_x)).py(px(wrap_y)).child(held(div()).child(field)))
            // The replace area's wrapper, its border alone while the area is hidden.
            .child(div().flex_none().px(px(wrap_x)).py(px(wrap_y)).children(replace_field.map(|field| held(div()).child(field))))
            .child(scopes)
            .child(div().flex_1().min_h_0().child(results))
            .child(footer)
            .children(self.history.render(window))
            .child(jolt_ui::window_mouse::resize_zones(&self.mouse, self.minimum))
            .children(blocker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_of_changes_need_a_repository() {
        let root = jolt_util::machine_path::MachinePath::new("/p");
        let (open, current) = ([root.join("a.rs")], root.join("b.rs"));
        let names = |has_repository, current| {
            let (scopes, local_changes) = scopes(root, has_repository, &[], &open, current);
            (scopes.into_iter().map(|scope| scope.name).collect::<Vec<_>>(), local_changes)
        };
        assert_eq!(
            names(false, None),
            (["All Places", "Project Files", "Recently Viewed Files", "Open Files"].map(str::to_owned).to_vec(), None)
        );
        let (names, local_changes) = names(true, Some(&*current));
        assert_eq!(names[local_changes.unwrap()], "All Changed Files");
        assert_eq!((names.len(), &*names[6], &*names[7]), (11, "Module 'p'", "Current File"));
    }
}
