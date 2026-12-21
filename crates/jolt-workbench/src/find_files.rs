// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/actions/FindSelectionInPathAction.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupPanel.java
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupScopeUIImpl.java
// - platform/lang-impl/src/com/intellij/find/replaceInProject/ReplaceInProjectManager.java
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (FindPopup, ComplexPopup)

use gpui::{App, AppContext, Context, Entity, EventEmitter, Window, div, prelude::*, px};
use jolt_editor::{
    Document, Opened, SearchOptions,
    search::{MATCHES_LIMIT, Search},
};
use jolt_ui::{ActionButton, ActiveTheme, PerformAction, splitter::Splitter, text_field::TextField};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

type Buffers = HashMap<PathBuf, Arc<Document>>;
pub(super) enum FindEvent {
    Close,
    Open(PathBuf, usize, usize),
    /// The replacements to make, and whether the popup closes (Replace All) or stays (Replace).
    Replace(Vec<FileChange>, bool),
}
impl EventEmitter<FindEvent> for FindFiles {}

pub(super) struct FileChange {
    pub path: PathBuf,
    pub stamp: u64,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

pub(super) fn stamp(doc: &Document) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    doc.contents().hash(&mut hash);
    hash.finish()
}

#[derive(Debug, Clone)]
struct Hit {
    path: Arc<PathBuf>,
    line: usize,
    start: usize,
    end: usize,
    stamp: u64,
    /// The usage's text before the match, the match and after it (`ChunkExtractor`).
    snippet: [String; 3],
}

/// `ChunkExtractor.MAX_LINE_LENGTH_TO_SHOW` and the room shown around a usage on a longer line.
const MAX_LINE_LENGTH_TO_SHOW: usize = 200;
const OFFSET_BEFORE_TO_SHOW_WHEN_LONG_LINE: usize = 40;
const OFFSET_AFTER_TO_SHOW_WHEN_LONG_LINE: usize = 100;

/// `ChunkExtractor.extractChunks`: the usage's line, or on a line over 200 characters 40 before
/// the usage and 100 after it, widened to the words at the ends when the usage starts and ends
/// with identifier characters; the leading whitespace left out (`isBeginning`).
fn snippet(doc: &Document, line: usize, start: usize, end: usize) -> [String; 3] {
    let base = doc.char_index(line, 0);
    let length = doc.line_len(line);
    let chars: Vec<char> = doc.line_slice(line, 0, length).chars().collect();
    let a = start.saturating_sub(base).min(length);
    let b = end.saturating_sub(base).min(length).max(a);
    let (mut from, mut to) = (0, length);
    if length > MAX_LINE_LENGTH_TO_SHOW {
        from = a.saturating_sub(OFFSET_BEFORE_TO_SHOW_WHEN_LONG_LINE);
        to = (b + OFFSET_AFTER_TO_SHOW_WHEN_LONG_LINE).min(length);
        // `StringUtil.isJavaIdentifierStart`.
        let identifier = |c: char| c.is_alphabetic() || c == '_' || c == '$';
        if b > a && identifier(chars[a]) && identifier(chars[b - 1]) {
            while to < length && identifier(chars[to - 1]) {
                to += 1;
            }
            while from > 0 && identifier(chars[from]) {
                from -= 1;
            }
            if from != 0 {
                from += 1;
            }
        }
    }
    while from < a && chars[from].is_whitespace() {
        from += 1;
    }
    let text = |x: usize, y: usize| chars[x..y].iter().collect::<String>();
    [text(from, a), text(a, b), text(b, to.max(b))]
}

fn load(path: &std::path::Path, buffers: &Buffers) -> Option<Arc<Document>> {
    if let Some(open) = buffers.get(path) {
        return Some(open.clone());
    }
    let kind = std::fs::symlink_metadata(path).ok()?.file_type();
    if !kind.is_file() {
        return None;
    }
    match jolt_editor::document::open(path) {
        Opened::Text(doc) => Some(doc),
        _ => None,
    }
}

/// `FindInProjectTask.findUsages`: the open files first (its priority phase, in their tabs'
/// order), then the scope's other files; the results ordered as
/// `FindPopupResultsAutoloadHandler.rowComparator` inserts them: the first result's file first,
/// the others by path, then line and offset.
fn scan(
    root: &std::path::Path,
    buffers: &Buffers,
    open: &[PathBuf],
    search: &Search,
    open_only: bool,
    mask: &str,
    limit: usize,
    cancel: &AtomicBool,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut paths: Vec<PathBuf> = open.iter().filter(|path| path.starts_with(root)).cloned().collect();
    if !open_only {
        let mut scope: Vec<PathBuf> = crate::search_everywhere::project_files(root).into_iter().map(|p| root.join(p)).collect();
        scope.sort_unstable();
        paths.extend(scope);
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    let masks: Vec<_> = mask
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .filter_map(|m| {
            let pattern = regex::escape(m).replace(r"\*", ".*").replace(r"\?", ".");
            regex::Regex::new(&format!("^{pattern}$")).ok()
        })
        .collect();
    for path in paths {
        if cancel.load(Ordering::Relaxed) || hits.len() >= limit {
            break;
        }
        if !masks.is_empty() && !masks.iter().any(|m| m.is_match(&path.file_name().unwrap_or_default().to_string_lossy())) {
            continue;
        }
        let Some(doc) = load(&path, buffers) else { continue };
        let path = Arc::new(path);
        let matches = search.find_all(&doc, limit - hits.len());
        if matches.is_empty() {
            continue;
        }
        let stamp = stamp(&doc);
        for (start, end) in matches {
            let line = doc.position_of(start).0;
            hits.push(Hit { stamp, path: path.clone(), line, start, end, snippet: snippet(&doc, line, start, end) });
        }
    }
    if let Some(first) = hits.first().map(|hit| hit.path.clone()) {
        hits.sort_by(|a, b| {
            (a.path != first)
                .cmp(&(b.path != first))
                .then_with(|| a.path.cmp(&b.path))
                .then(a.line.cmp(&b.line))
                .then(a.start.cmp(&b.start))
        });
    }
    hits
}

/// `REPLACE_ALL`'s keystroke text (`KeymapUtil.getKeystrokeText`): Option, Shift and Enter on
/// macOS (`MacKeymapUtil`'s symbols), else Alt+Shift+Enter.
fn replace_all_text() -> String {
    if cfg!(target_os = "macos") {
        jolt_ui::popup_menu::mac_shortcut_text(&[(false, true, true, false, "enter")])
    } else {
        "Alt+Shift+Enter".to_owned()
    }
}

/// FindBundle `find.popup.replace.selected.button`: "Replace", with the count from two selected
/// usages.
fn replace_selected_text(selected: usize) -> String {
    if selected < 2 { "Replace".to_owned() } else { format!("Replace {selected} Occurrences") }
}

/// `myOKHintLabel`: `KeymapUtil.getKeystrokeText(ENTER_WITH_MODIFIERS)`, Enter with Command on
/// macOS (`MacKeymapUtil`'s symbols), with Control elsewhere.
fn ok_hint_text() -> String {
    if cfg!(target_os = "macos") {
        jolt_ui::popup_menu::mac_shortcut_text(&[(false, false, false, true, "enter")])
    } else {
        "Ctrl+Enter".to_owned()
    }
}

/// `PopupUtil.applyPreviewTitleInsets`: the New UI's border around the preview's title.
const PREVIEW_TITLE_INSETS: [f32; 4] = [10., 20., 6., 0.];
/// The longest folder the preview's title shows (`updatePreviewRunnable`'s `maxLength`).
const PREVIEW_TITLE_MAX_LENGTH: usize = 120;
/// `HighlighterLayer.ADDITIONAL_SYNTAX`.
const ADDITIONAL_SYNTAX: i32 = 3100;

/// `Popup.Selection.leftRightInset`, `Popup.Selection.innerInsets` (0, 8) and
/// `Popup.Selection.arc` (`configListRendererFixedHeight`).
fn popup_selection(cx: &App) -> (f32, f32, f32) {
    let theme = cx.theme();
    let inset = theme.int("Popup.Selection.leftRightInset", 8) as f32;
    let inner = f32::from(theme.insets("Popup.Selection.innerInsets", jolt_theme::Insets::new(0, 8, 0, 8)).left);
    (inset, inner, theme.int("Popup.Selection.arc", 8) as f32)
}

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
    let foreground = selection.unwrap_or_else(|| jolt_ui::current_theme::table::foreground(theme));
    let info = theme.color_or("Component.infoForeground", 0x999999);
    let (ordinal, repeated) = match selection {
        Some(selection) => (selection, selection),
        None => (info, info.opacity(0.5)),
    };
    let [before, matched, after] = &hit.snippet;
    let usage = ColoredCell::new(height).ipad(0., 0.).append_all([
        Fragment::new(before.clone(), foreground),
        Fragment::new(matched.clone(), foreground).search_match(true),
        Fragment::new(after.clone(), foreground),
    ]);
    let name = hit.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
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

/// `myResultsPreviewTable`: a `JBTable` of one column, no header, rows `List.rowHeight` tall
/// drawn by `UsageTableCellRenderer` (a `SelectablePanel`, `configListRendererFixedHeight`), its
/// selection always painted focused, not focusable, no hover, on the popup's background, its
/// empty text centered.
fn results_table(
    rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>>,
    root: PathBuf,
    cx: &mut Context<jolt_ui::table::Table>,
) -> jolt_ui::table::Table {
    let _ = root;
    let (inset, inner, arc) = popup_selection(cx);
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
        header: false,
        row_height: Some(f32::from(jolt_ui::current_theme::list::row_height(theme))),
        hover: false,
        panel_selection: Some((inset, arc)),
        background: Some(theme.color_or("Popup.background", 0x26282C)),
        focusable: false,
        always_focused: true,
        empty_text_above_center: false,
    });
    // The table sits in `scrollContent`, a panel with the load-more row, not straight in the
    // viewport, so `TableExpandableItemsHandler.isEnabled` is false: no hints for cut-off usages.
    table.set_expandable_items_enabled(false, cx);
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

pub(super) struct FindFiles {
    replace: bool,
    history: jolt_ui::popup_menu::ContextMenu,
    replacement: Entity<TextField>,
    /// `FindPopupDirectoryChooser`'s combo box, `FindPopupScopeUIImpl`'s module combo box and the
    /// scope chooser's.
    directory: Entity<jolt_ui::combo_box::ComboBox>,
    module: Entity<jolt_ui::combo_box::ComboBox>,
    custom_scope: Entity<jolt_ui::combo_box::ComboBox>,
    scope: Scope,
    /// The counts the info label shows, quoted by Replace All's question (`myUsagesCount`,
    /// `myFilesCount`).
    usages_count: String,
    files_count: String,
    /// The header's info label (`header.infoLabel`).
    info: String,
    root: PathBuf,
    buffers: Arc<Buffers>,
    /// The open files in their tabs' order (`FileEditorManager.getOpenFiles`).
    open: Arc<Vec<PathBuf>>,
    field: Entity<TextField>,
    /// `FindPopupHeader`'s file mask combo box and its check box.
    mask: Entity<jolt_ui::combo_box::ComboBox>,
    mask_on: bool,
    options: SearchOptions,
    /// `MyPinAction` (`UISettings.pinFindInPath`) and the Open results in new tab check box
    /// (`FindSettings.isShowResultsInSeparateView`).
    pinned: bool,
    new_tab: bool,
    hits: Arc<Vec<Hit>>,
    /// The results' table (`myResultsPreviewTable`) and the rows its renderer reads.
    table: Entity<jolt_ui::table::Table>,
    rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>>,
    status: String,
    selected: usize,
    /// The selected usage's document, once read.
    preview: Option<Arc<Document>>,
    /// `myUsagePreviewPanel`'s editor, its document, and the usage it shows.
    preview_editor: Option<(Arc<Document>, Entity<jolt_editor::Editor>)>,
    preview_usage: Option<(Arc<PathBuf>, usize, usize)>,
    cancel: Arc<AtomicBool>,
    job: Option<gpui::Task<()>>,
    preview_job: Option<gpui::Task<()>>,
}

impl Drop for FindFiles {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl FindFiles {
    pub fn new(
        root: PathBuf,
        directory_root: Option<PathBuf>,
        open: Vec<(PathBuf, Arc<Document>)>,
        query: String,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let directory_text = directory_root.as_ref().unwrap_or(&root).display().to_string();
        // `ComboBox(200)`, editable, the recent directories its items.
        let directory = cx.new(|cx| {
            let mut combo = jolt_ui::combo_box::ComboBox::editable(vec![directory_text.clone().into()], &directory_text, cx);
            combo.set_width(DIRECTORY_COMBO_WIDTH);
            combo
        });
        // `FindPopupScopeUIImpl`: the project's modules (one, the project's folder, as Jolt has no
        // modules), and the scope chooser on its default scope.
        let module_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let module = cx.new(|cx| jolt_ui::combo_box::ComboBox::new(vec![module_name.into()], 0, cx));
        let custom_scope = cx.new(|cx| jolt_ui::combo_box::ComboBox::new(vec!["All Places".into()], 0, cx));
        let replacement = cx.new(|cx| {
            let mut field = TextField::new(cx);
            // The results move on Up and Down.
            field.claim_keys(&["up", "down"]);
            field
        });
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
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
        // `FindSettings.getRecentFileMasks`, newest last, listed newest first, the newest selected
        // (`initByModel`): `LangFindSettingsImpl`'s masks for IntelliJ IDEA's primary language.
        let masks: Vec<gpui::SharedString> = RECENT_FILE_MASKS.iter().rev().map(|mask| (*mask).into()).collect();
        let mask = cx.new(|cx| jolt_ui::combo_box::ComboBox::editable(masks, RECENT_FILE_MASKS[RECENT_FILE_MASKS.len() - 1], cx));
        // The shared single-line field can also show a multiline selection as a
        // literal regex. Keep Windows and Unix line breaks interchangeable.
        let multiline = query.contains(['\n', '\r']);
        let query = if multiline {
            query.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(regex::escape).collect::<Vec<_>>().join(r"\r?\n")
        } else {
            query
        };
        field.update(cx, |f, cx| f.set_text(&query, cx));
        mask.update(cx, |combo, cx| combo.set_enabled(false, cx));
        cx.subscribe(&field, |this, _, _, cx| this.search(cx)).detach();
        for combo in [&mask, &directory] {
            if let Some(editor) = combo.read(cx).editor().cloned() {
                cx.subscribe(&editor, |this, _, _, cx| this.search(cx)).detach();
            }
        }
        TextField::focus(&field, window, cx);
        let rows: std::rc::Rc<std::cell::RefCell<Arc<Vec<Hit>>>> = Default::default();
        let table = cx.new(|cx| results_table(rows.clone(), root.clone(), cx));
        cx.subscribe(&table, |this, _, event: &jolt_ui::table::TableEvent, cx| match event {
            jolt_ui::table::TableEvent::SelectionChanged(Some(row)) if *row != this.selected => this.select(*row, cx),
            jolt_ui::table::TableEvent::DoubleClicked(_) => this.open(cx),
            _ => {}
        })
        .detach();
        let mut panel = Self {
            history: Default::default(),
            replace,
            replacement,
            directory,
            module,
            custom_scope,
            scope: if directory_root.is_some() { Scope::Directory } else { Scope::Project },
            usages_count: String::new(),
            files_count: String::new(),
            info: String::new(),
            root,
            open: Arc::new(open.iter().map(|(path, _)| path.clone()).collect()),
            buffers: Arc::new(open.into_iter().collect()),
            field,
            mask,
            mask_on: false,
            options: SearchOptions { regex: multiline, ..Default::default() },
            pinned: false,
            new_tab: false,
            hits: Arc::default(),
            table,
            rows,
            status: String::new(),
            selected: 0,
            preview: None,
            preview_editor: None,
            preview_usage: None,
            cancel: Arc::default(),
            job: None,
            preview_job: None,
        };
        panel.search(cx);
        panel
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.job = None;
        self.preview_job = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.selected = 0;
        self.set_hits(Arc::default(), cx);
        self.preview = None;
        self.status.clear();
        // `resetUi`.
        self.info.clear();
        cx.notify();
        let query = self.field.read(cx).text().to_owned();
        let search = match Search::new(&query, self.options) {
            None => return,
            Some(Err(e)) => {
                self.status = e.lines().last().unwrap_or("Invalid regular expression").into();
                return;
            }
            Some(Ok(s)) => s,
        };
        self.status = "Searching…".into();
        let Some(root) = self.search_root(cx) else {
            self.status = "Choose a directory in this project".into();
            return;
        };
        let buffers = self.buffers.clone();
        let open = self.open.clone();
        let open_only = false;
        let mask = self.file_mask(cx);
        let cancel = self.cancel.clone();
        self.job = Some(cx.spawn(async move |this, cx| {
            // FindPopupPanel.myPreviewUpdater coalesces document changes for 50ms.
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let hits =
                cx.background_spawn(async move { scan(&root, &buffers, &open, &search, open_only, &mask, MATCHES_LIMIT, &cancel) }).await;
            this.update(cx, |this, cx| {
                let files = hits.chunk_by(|a, b| a.path == b.path).count();
                this.update_info_label(hits.len(), files, hits.len() == MATCHES_LIMIT);
                if hits.is_empty() {
                    this.status = "Nothing found".into();
                }
                this.set_hits(Arc::new(hits), cx);
                this.select(0, cx);
            })
            .ok();
        }));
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

    /// The folder the scope searches: the project's, or the Directory scope's when it is one of
    /// the project's folders.
    fn search_root(&self, cx: &App) -> Option<PathBuf> {
        if self.scope != Scope::Directory {
            return Some(self.root.clone());
        }
        let path = self.root.join(self.directory.read(cx).selected_text(cx).as_ref());
        path.canonicalize().ok().filter(|p| p.is_dir() && self.root.canonicalize().is_ok_and(|r| p.starts_with(r)))
    }

    /// The file mask, when its check box is on (`FindModel.getFileFilter`).
    fn file_mask(&self, cx: &App) -> String {
        if self.mask_on { self.mask.read(cx).selected_text(cx).to_string() } else { String::new() }
    }

    fn remember(&self, cx: &mut App) {
        jolt_editor::FindHistory::remember(0, self.field.read(cx).text().to_owned(), cx);
        if self.replace {
            jolt_editor::FindHistory::remember(1, self.replacement.read(cx).text().to_owned(), cx);
        }
    }
    /// The results changed: the table's model with them.
    fn set_hits(&mut self, hits: Arc<Vec<Hit>>, cx: &mut Context<Self>) {
        *self.rows.borrow_mut() = hits.clone();
        let (count, status) = (hits.len(), self.empty_text(cx));
        self.hits = hits;
        self.table.update(cx, |table, cx| {
            table.set_row_count(count, cx);
            table.set_empty_text(status, cx);
        });
    }

    /// `showEmptyText`: FindBundle `message.type.search.query` before anything is asked for,
    /// else the search's state.
    fn empty_text(&self, cx: &App) -> String {
        if self.field.read(cx).text().is_empty() && !self.mask_on {
            "Type search query to find in files".to_owned()
        } else {
            self.status.clone()
        }
    }

    /// `UsagePreviewPanel.updateLayout`: an editor on the selected usage's document, made again
    /// when the document changes (`createEditor`), the usage highlighted and centered
    /// (`highlight`); and its VCS change markers, as every editor of a tracked file has.
    fn update_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(doc), Some(hit)) = (self.preview.clone(), self.hits.get(self.selected)) else { return };
        let usage = (hit.path.clone(), hit.start, hit.end);
        let editor = match &self.preview_editor {
            Some((shown, editor)) if Arc::ptr_eq(shown, &doc) => editor.clone(),
            _ => {
                let editor = cx.new(|cx| {
                    let mut editor = jolt_editor::Editor::new(doc.clone(), window, cx);
                    editor.set_kind(jolt_editor::EditorKind::Preview, cx);
                    editor.set_viewer(true, cx);
                    editor
                });
                self.preview_editor = Some((doc.clone(), editor.clone()));
                self.preview_usage = None;
                let (path, text) = (hit.path.clone(), doc.text(0, doc.len_chars()));
                let target = editor.downgrade();
                cx.spawn(async move |_, cx| {
                    let ranges = cx.background_spawn(async move { crate::editor_area::line_status_ranges(&path, &text) }).await;
                    target.update(cx, |editor, cx| editor.set_line_status(ranges, cx)).ok();
                })
                .detach();
                editor
            }
        };
        if self.preview_usage.as_ref() == Some(&usage) {
            return;
        }
        self.preview_usage = Some(usage);
        let (start, end) = (hit.start, hit.end);
        editor.update(cx, |editor, cx| {
            // `EditorColors.SEARCH_RESULT_ATTRIBUTES` over the usage, on `ADDITIONAL_SYNTAX`.
            let attributes = cx.theme().scheme_attributes("SEARCH_RESULT_ATTRIBUTES");
            let mut highlighter =
                jolt_editor::markup::RangeHighlighter::new(jolt_editor::markup::TargetArea::Exact { start, end }, ADDITIONAL_SYNTAX);
            highlighter.background = attributes.as_ref().and_then(|a| a.background).map(jolt_ui::hsla);
            highlighter.stripe_color = attributes.as_ref().and_then(|a| a.error_stripe).map(jolt_ui::hsla);
            editor.set_highlighters(vec![highlighter], cx);
            editor.move_caret_and_center(end, cx);
        });
    }

    /// `previewPanel`: `myUsagePreviewTitle` over the preview's editor.
    fn preview_pane(&self, hit: &Hit, cx: &App) -> gpui::AnyElement {
        let theme = cx.theme();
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
        let height = jolt_ui::colored_text::ColoredCell::preferred_height(cx);
        let mut title = jolt_ui::colored_text::ColoredCell::new(height)
            .append(jolt_ui::colored_text::Fragment::new(name, theme.color_or("Label.foreground", 0xDFE1E5)));
        if let Some(folder) = folder {
            // `spaceAndThinSpace`, in `UIUtil.getContextHelpForeground` (`Label.infoForeground`).
            title = title.append(jolt_ui::colored_text::Fragment::new(
                format!(" \u{2009}{folder}"),
                theme.color_or("Label.infoForeground", 0x8C8C8C),
            ));
        }
        let [top, left, bottom, right] = PREVIEW_TITLE_INSETS;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().pt(px(top)).pl(px(left)).pb(px(bottom)).pr(px(right)).h(px(top + height + bottom)).child(title))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(jolt_ui::current_theme::editor::background(theme))
                    .children(self.preview_editor.as_ref().map(|(_, editor)| editor.clone())),
            )
            .into_any_element()
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        cx.notify();
        self.selected = index;
        let Some(hit) = self.hits.get(index) else { return };
        self.table.update(cx, |table, cx| table.select(Some(index), cx));
        let path = hit.path.clone();
        // `myPreviewUpdater`: the same file's preview stays while the next usage is read.
        if self.preview_usage.as_ref().is_none_or(|(shown, _, _)| *shown != path) {
            self.preview = None;
        }
        let buffers = self.buffers.clone();
        self.preview_job = Some(cx.spawn(async move |this, cx| {
            let doc = cx.background_spawn(async move { load(&path, &buffers) }).await;
            this.update(cx, |this, cx| {
                this.preview = doc;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The replacements for `hits`, one per file, or `None` when a file changed since the search
    /// (`ReplaceInProjectManager.replaceUsage` revalidates each match).
    fn changes(&self, hits: &[Hit], search: &Search, replacement: &str) -> Option<Vec<FileChange>> {
        let mut changes = Vec::new();
        for group in hits.chunk_by(|a, b| a.path == b.path) {
            let first = &group[0];
            let doc = load(&first.path, &self.buffers).filter(|d| stamp(d) == first.stamp)?;
            let mut text = String::new();
            let mut end = first.start;
            for hit in group {
                text.push_str(&doc.text(end, hit.start));
                text.push_str(&search.replacement(&doc, hit.start, hit.end, replacement));
                end = hit.end;
            }
            changes.push(FileChange { path: (*first.path).clone(), stamp: first.stamp, start: first.start, end, text });
        }
        Some(changes)
    }

    fn file_changed(&mut self, cx: &mut Context<Self>) {
        self.set_hits(Arc::default(), cx);
        self.status = "File changed. Run search again.".into();
        cx.notify();
    }

    /// `myReplaceSelectedButton`: the selected usage replaced, its row removed and the row at its
    /// index selected (`replaced`), the popup left open.
    fn replace_selected(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(self.selected) else { return };
        let Some(Ok(search)) = Search::new(self.field.read(cx).text(), self.options) else { return };
        let replacement = self.replacement.read(cx).text().to_owned();
        let Some(changes) = self.changes(std::slice::from_ref(hit), &search, &replacement) else {
            return self.file_changed(cx);
        };
        self.remember(cx);
        cx.emit(FindEvent::Replace(changes, false));
    }

    /// The editor area made the selected usage's replacement in `doc`: `tableModel.removeRow`,
    /// the same file's later usages moved by the change (their range markers), and the row at
    /// the removed one's index selected (`ScrollingUtil.ensureSelectionExists`).
    pub(super) fn replaced(&mut self, change: &FileChange, doc: Arc<Document>, cx: &mut Context<Self>) {
        let row = self.selected;
        let delta = change.text.len() as isize - (change.end - change.start) as isize;
        let new_stamp = stamp(&doc);
        Arc::make_mut(&mut self.buffers).insert(change.path.clone(), doc);
        let mut hits: Vec<Hit> = self.hits.iter().cloned().collect();
        if row < hits.len() {
            hits.remove(row);
        }
        for hit in hits.iter_mut().filter(|hit| *hit.path == change.path) {
            hit.stamp = new_stamp;
            if hit.start >= change.end {
                hit.start = (hit.start as isize + delta) as usize;
                hit.end = (hit.end as isize + delta) as usize;
            }
        }
        // The info label keeps its counts (`onRowRemoved` only forgets the row).
        self.set_hits(Arc::new(hits), cx);
        self.preview_usage = None;
        self.preview_editor = None;
        let count = self.hits.len();
        if count > 0 {
            self.select(row.min(count - 1), cx);
        }
        cx.notify();
    }

    /// `myReplaceAllButton` (`doOK(false)`): with more than one row in more than one file, after
    /// `ReplaceInProjectManager.showReplaceAllConfirmDialog`; then every usage in the scope, found
    /// again without the popup's limit, is replaced and the popup closes.
    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let find = self.field.read(cx).text().to_owned();
        let replacement = self.replacement.read(cx).text().to_owned();
        if self.hits.len() > 1 && self.files_count != "1" {
            // FindBundle `find.replace.all.confirmation` (`.long.text` past 400 characters).
            let message = if find.encode_utf16().count() < 400 && replacement.encode_utf16().count() < 400 {
                format!("Replace {} occurrences of '{find}'\nacross {} files with '{replacement}'?", self.usages_count, self.files_count)
            } else {
                format!(
                    "Replace {} occurrences of\n'{}'\n\nacross {} files with\n'{}'?",
                    self.usages_count,
                    jolt_ui::strings::shorten_text_with_ellipsis(&find, 400, 200),
                    self.files_count,
                    jolt_ui::strings::shorten_text_with_ellipsis(&replacement, 400, 200)
                )
            };
            let options = jolt_ui::alert_dialog::AlertOptions {
                title: "Replace All".into(),
                message: message.into(),
                // `MessageDialogBuilder.yesNo`: `find.replace.command` and `Messages.getCancelButton`.
                options: vec!["Replace".into(), "Cancel".into()],
                default: 0,
                icon: jolt_ui::alert_dialog::AlertIcon::Question,
                do_not_ask: None,
                help: false,
            };
            let this = cx.weak_entity();
            let handle = window.window_handle();
            jolt_ui::alert_dialog::AlertDialog::show(
                options,
                window,
                move |choice, cx| {
                    if choice == Some(0) {
                        handle.update(cx, |_, _, cx| this.update(cx, |this, cx| this.do_replace_all(cx)).ok()).ok();
                    }
                },
                cx,
            );
            return;
        }
        self.do_replace_all(cx);
    }

    fn do_replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(search)) = Search::new(self.field.read(cx).text(), self.options) else { return };
        let Some(root) = self.search_root(cx) else { return };
        let replacement = self.replacement.read(cx).text().to_owned();
        let (buffers, open, mask) = (self.buffers.clone(), self.open.clone(), self.file_mask(cx));
        self.remember(cx);
        self.job = Some(cx.spawn(async move |this, cx| {
            let search = Arc::new(search);
            let found = search.clone();
            let hits = cx
                .background_spawn(async move { scan(&root, &buffers, &open, &found, false, &mask, usize::MAX, &AtomicBool::new(false)) })
                .await;
            this.update(cx, |this, cx| match this.changes(&hits, &search, &replacement) {
                Some(changes) => cx.emit(FindEvent::Replace(changes, true)),
                None => this.file_changed(cx),
            })
            .ok();
        }));
    }

    fn open(&self, cx: &mut Context<Self>) {
        if let Some(hit) = self.hits.get(self.selected) {
            self.remember(cx);
            cx.emit(FindEvent::Open((*hit.path).clone(), hit.start, hit.end))
        }
    }

    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEscape" => cx.emit(FindEvent::Close),
            // `MyEnterAction`: in the replace state, the Replace button.
            "EditorEnter" if self.replace => self.replace_selected(cx),
            "EditorTab" if self.replace => TextField::focus(&self.replacement, window, cx),
            "EditorEnter" => self.open(cx),
            "EditorDown" | "FindNext" => self.select((self.selected + 1).min(self.hits.len().saturating_sub(1)), cx),
            "EditorUp" | "FindPrevious" => self.select(self.selected.saturating_sub(1), cx),
            _ => {}
        }
    }

    /// `mySearchTextArea` (index 0) or `myReplaceTextArea` (1), in the border
    /// `configureTextAreaComponent` gives them (5, 3): the history button, the clear and new line
    /// buttons, then the extra actions (`setExtraActions`): Match case, Words and Regex for the
    /// search, Preserve case for the replacement.
    fn text_area(
        &self,
        index: usize,
        selected: gpui::Hsla,
        (selected_hovered, selected_pressed): (gpui::Hsla, gpui::Hsla),
        fg: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> jolt_ui::search_text_area::SearchTextArea {
        use jolt_ui::search_text_area::{FieldBorder, SearchTextArea, Style};
        let editor = if index == 0 { self.field.clone() } else { self.replacement.clone() };
        let frame = jolt_ui::search_text_area::Frame { top: 5., left: 3., bottom: 5., right: 3. };
        let history = ActionButton::new(("find-history", index), "expui/inline/searchHistory.svg")
            .help(jolt_ui::search_text_area::history_tooltip(index == 0, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                let field = if index == 0 { this.field.clone() } else { this.replacement.clone() };
                jolt_editor::FindHistory::show(this, |a| &mut a.history, index, field, window, cx);
            }));
        // `NewLineAction`: multiline search isn't ported.
        let new_line = ActionButton::new(("find-new-line", index), "expui/inline/newLine.svg")
            .help(jolt_ui::search_text_area::new_line_tooltip(cx))
            .unported();
        // `FindPopupPanel` doesn't turn islands on; its icons panel is laid out once, keeping the
        // clear button's room.
        let style = Style { islands: false, border: FieldBorder::SearchArea, reserve_clear: true };
        let clear = (!editor.read(cx).text().is_empty())
            .then(|| SearchTextArea::clear_button(if index == 0 { "find-clear" } else { "replace-clear" }, editor.clone()));
        let mut area = SearchTextArea::new(
            if index == 0 { "find-field" } else { "replace-field" },
            editor,
            frame,
            style,
            SearchTextArea::button(history),
            SearchTextArea::button(new_line),
        )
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
            let help = jolt_ui::search_text_area::option_tooltip(key, cx);
            let active = *option(&mut self.options.clone());
            area = area.extra(
                SearchTextArea::button(ActionButton::new(("find-option", index * 3 + i), icon))
                    .help(help)
                    .selected(active, selected, fg)
                    .selected_states(selected_hovered, selected_pressed)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let value = option(&mut this.options);
                        *value = !*value;
                        let field = if index == 0 { this.field.clone() } else { this.replacement.clone() };
                        TextField::focus(&field, window, cx);
                        this.search(cx);
                    })),
            );
        }
        area
    }

    /// The shortcuts registered on the panel: each search option's mnemonic
    /// (`ActionUtil.getMnemonicAsShortcut`, `KeymapUtil.getShortcutsForMnemonicCode`: Control
    /// and Option, or Option alone, with the letter on macOS; Alt elsewhere), each scope toggle's
    /// (`ActionButtonWithText.updateMnemonic`: Control and Option on macOS, Alt elsewhere),
    /// `REPLACE_ALL` (Shift, Alt and Enter) and `RESET_FILTERS` (Shift, Alt and Backspace).
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let handled = match stroke.key.as_str() {
            // Escape is registered on the root pane and Enter (`MyEnterAction`) on the panel, for
            // whatever has the focus, such as a button; the text fields' come as actions
            // (`perform`).
            "escape" if !stroke.modifiers.modified() => {
                cx.emit(FindEvent::Close);
                true
            }
            "enter" if !stroke.modifiers.modified() => {
                if self.replace {
                    self.replace_selected(cx)
                } else {
                    self.open(cx)
                }
                true
            }
            _ => self.custom_shortcut(stroke, window, cx),
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// The same shortcuts when the keymap binds their keys to an action, which gpui dispatches
    /// before key listeners: the panel's own come first, as `IdeKeyEventDispatcher` takes a
    /// component's custom shortcuts before the keymap's.
    fn shortcut_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let strokes = cx.try_global::<jolt_ui::popup_menu::ActionKeystrokes>().map(|strokes| (strokes.0)(&action.id)).unwrap_or_default();
        for stroke in strokes {
            // gpui's keystroke syntax: the modifiers, then the key, joined by dashes.
            let mut parts: Vec<&str> = stroke.split('-').collect();
            let Some(key) = parts.pop() else { continue };
            let mut keystroke = gpui::Keystroke { key: key.to_owned(), ..Default::default() };
            for part in parts {
                match part {
                    "ctrl" => keystroke.modifiers.control = true,
                    "alt" => keystroke.modifiers.alt = true,
                    "shift" => keystroke.modifiers.shift = true,
                    "cmd" => keystroke.modifiers.platform = true,
                    _ => {}
                }
            }
            if self.custom_shortcut(&keystroke, window, cx) {
                return cx.stop_propagation();
            }
        }
    }

    /// Runs the panel's shortcut for `stroke`, if it has one.
    fn custom_shortcut(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let modifiers = &stroke.modifiers;
        let key = stroke.key.as_str();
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
        let mac = cfg!(target_os = "macos");
        let option_mnemonic = if mac { true } else { !modifiers.control };
        let scope_mnemonic = if mac { modifiers.control } else { !modifiers.control };
        let option = match key {
            "c" => Some(&mut self.options.case_sensitive),
            "w" => Some(&mut self.options.whole_words),
            "x" => Some(&mut self.options.regex),
            "e" => Some(&mut self.options.preserve_case),
            _ => None,
        };
        if let Some(option) = option.filter(|_| option_mnemonic) {
            *option = !*option;
            // `MySwitchStateToggleAction.setSelected`: `scheduleResultsUpdate`.
            self.search(cx);
            return true;
        }
        let scope = Scope::ALL.into_iter().find(|(_, label)| {
            label.find('&').and_then(|i| label[i + 1..].chars().next()).is_some_and(|c| c.to_ascii_lowercase().to_string() == key)
        });
        if let Some((scope, _)) = scope.filter(|_| scope_mnemonic) {
            self.scope = scope;
            self.search(cx);
            return true;
        }
        false
    }

    /// `resetAllFilters`: the file mask off and the search options cleared.
    fn reset_all_filters(&mut self, cx: &mut Context<Self>) {
        self.mask_on = false;
        self.mask.update(cx, |combo, cx| combo.set_enabled(false, cx));
        self.options.case_sensitive = false;
        self.options.whole_words = false;
        self.options.regex = false;
        self.search(cx);
    }

    /// The results (`myPreviewSplitter`, vertical at a third): the table in its scroll pane (an
    /// empty border of 4 at its bottom) over the preview, which shows once there are results.
    fn results(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let status = self.empty_text(cx);
        self.table.update(cx, |table, cx| table.set_empty_text(status, cx));
        let table = div().size_full().pb(px(RESULTS_BOTTOM)).child(self.table.clone());
        let Some(hit) = self.hits.get(self.selected) else {
            return table.into_any_element();
        };
        let _ = window;
        let rows = table;
        let pane = self.preview_pane(hit, cx);
        // FindPopupPanel.myPreviewSplitter
        // The divider in `Separator.color`, its ends kept clear of the text fields' border insets
        // (`setBlindZone` with `ComplexPopup.textFieldBorderInsets`).
        let theme = cx.theme();
        let insets = theme.insets("ComplexPopup.TextField.borderInsets", jolt_theme::Insets::new(0, 12, 0, 12));
        Splitter::new("find-preview-splitter", true, 0.33, rows, pane)
            .divider_color(theme.color_or("Separator.separatorColor", 0x515151))
            .blind_zone(f32::from(insets.left), f32::from(insets.right))
            .into_any_element()
    }
}

/// `ComboBox(200)`: the directory chooser's combo box's preferred width.
const DIRECTORY_COMBO_WIDTH: f32 = 200.;
/// `FindSettings.getRecentFileMasks` on a fresh configuration, newest last: `LangFindSettingsImpl`
/// with IntelliJ IDEA's primary language, Java (its `properties` and `jsp`), then `xml`, `html`
/// and `css`, each added in reverse.
const RECENT_FILE_MASKS: &[&str] = &["*.css", "*.html", "*.xml", "*.jsp", "*.properties", "*.java"];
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
/// The header's hidden loading icon (`EmptyIcon.ICON_16`).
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
    /// The scope toolbar's buttons (`createScopeToolbar`: `ActionButtonWithText` in the New UI,
    /// its margins and 4, 2, 4, 2 more, an empty right border of 4, `JBFont.medium()`, set after
    /// `updateUI`), the scope's empty icon taking no room.
    fn scope_toggle(selected: bool, cx: &App) -> jolt_ui::TextToggle {
        jolt_ui::TextToggle {
            selected,
            margins: (4., 6., 4., 6.),
            border: (0., 0., 0., 4.),
            font_size: cx.theme().ui_font_size - px(1.),
            empty_icon: false,
            foreground: None,
        }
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
        let check_width = CheckBox::width("File mask:", window, cx);
        let check_x = mask_x + combo_padding - SMALL_GAP - check_width;
        let button_y = ((row_height - button) / 2.).floor();
        let mask_toggle = cx.listener(|this, on: &bool, window, cx| {
            this.mask_on = *on;
            this.mask.update(cx, |combo, cx| combo.set_enabled(*on, cx));
            match (*on, this.mask.read(cx).editor().cloned()) {
                (true, Some(editor)) => TextField::focus(&editor, window, cx),
                _ => TextField::focus(&this.field, window, cx),
            }
            this.search(cx);
        });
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
                    .size(px(LOADING_ICON)),
            )
            .child(div().absolute().left(px(check_x)).top(px(baseline - jolt_ui::checkbox::BASELINE as f32)).child(
                CheckBox::new("find-mask", "File mask:", self.mask_on).on_toggle(move |on, window, cx| mask_toggle(&on, window, cx)),
            ))
            .child(
                div()
                    .absolute()
                    .left(px(mask_x))
                    .top(px(baseline - jolt_ui::form_layout::FIELD_BASELINE as f32))
                    .w(px(mask_width))
                    .child(self.mask.clone()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(filter_x))
                    .top(px(button_y))
                    // `ActionButton`s at `DEFAULT_MINIMUM_BUTTON_SIZE`.
                    .child(ActionButton::new("find-filter", "expui/general/filter.svg").size(px(button)).unported()),
            )
            .child(div().absolute().left(px(pin_x)).top(px(button_y)).child(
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
const SCOPE_COMBO_WIDTH: f32 = 300.;
/// `mySearchComponent.setColumns(25)`.
const SEARCH_COLUMNS: f32 = 25.;
/// The scope chooser's browse button and the directory chooser's (`FixedSizeButton`, as tall as
/// its combo box, square), and the directory chooser's Recursive toolbar (a 26 by 24 button in
/// the toolbar's 3 pixel insets).
const FIXED_SIZE_BUTTON: f32 = jolt_ui::combo_box::HEIGHT;
const RECURSIVE_TOOLBAR: f32 = 26. + 2. * 3.;
/// `showUI`: the room for the header's hidden loading icon, and the popup's place from the
/// frame's top (135 with the navigation bar, `UISettings.showNavigationBar`, on by default).
const LOADING_ICON_ROOM: f32 = 24.;
const TOP_OFFSET: f32 = 135.;

impl FindFiles {
    /// The panel's preferred size (`MigLayout`): its rows' widest and their heights, the
    /// results' scroll pane at the table's preferred viewport (`1 + getRowHeight() * 4`).
    pub(super) fn preferred_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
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
            + CheckBox::width("File mask:", window, cx)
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
        };
        let search_width =
            jolt_ui::search_text_area::SearchTextArea::preferred_width(frame, style, SEARCH_COLUMNS * width("m", &font), false, 3)
                + 2. * wrap_x;
        let search_height = 2. * wrap_y + jolt_ui::search_text_area::SearchTextArea::height(frame, style);
        let scopes = scopes_insets(cx);
        let toolbar: f32 = Scope::ALL
            .iter()
            .map(|(_, label)| {
                jolt_ui::ActionButtonWithText::toggle_size(&label.replace('&', ""), &Self::scope_toggle(false, cx), window, cx).0
            })
            .sum();
        let cards = (DIRECTORY_COMBO_WIDTH + FIXED_SIZE_BUTTON + RECURSIVE_TOOLBAR)
            .max(SCOPE_COMBO_WIDTH)
            .max(SCOPE_COMBO_WIDTH + FIXED_SIZE_BUTTON);
        let scopes_width = f32::from(scopes.left + scopes.right) + toolbar + SCOPES_GAP + cards;
        let scopes_height = f32::from(scopes.top + scopes.bottom) + jolt_ui::combo_box::HEIGHT;
        let bottom = bottom_insets(cx);
        let gap = (BUTTON_GAP_LEFT - 2. * jolt_ui::button::INSETS).max(0.);
        let mut bottom_width = f32::from(bottom.left + bottom.right)
            + CheckBox::width("Open results in new tab", window, cx)
            + width(&ok_hint_text(), &font)
            + gap
            + Button::width("Open in Find Window", window, cx);
        if self.replace {
            bottom_width += gap + Button::width("Replace All", window, cx) + gap + Button::width(&replace_selected_text(0), window, cx);
        }
        let bottom_height = f32::from(bottom.top + bottom.bottom) + jolt_ui::button::HEIGHT;
        let results = 1. + jolt_ui::table::Table::row_height(cx) * 4. + RESULTS_BOTTOM;
        gpui::size(
            header_width.max(search_width).max(scopes_width).max(bottom_width),
            // The replace area's wrapper, the area hidden in the find state.
            header_height
                + search_height
                + if self.replace { search_height } else { 2. * wrap_y }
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
    let preferred = popup.read(cx).preferred_size(parent, cx);
    let minimum = gpui::size(preferred.width + LOADING_ICON_ROOM, preferred.height * 2.);
    let size = gpui::size((minimum.width * 1.15).trunc(), (minimum.height * 1.5).trunc());
    let frame = parent.bounds();
    let x = ((f32::from(frame.size.width) - preferred.width) / 2.).trunc();
    let origin = frame.origin + gpui::point(px(x), px(TOP_OFFSET));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(origin, gpui::size(px(size.width), px(size.height))))),
        titlebar: None,
        focus: true,
        // A dialog the frame owns: a normal window, which the frame's activation orders above it.
        kind: gpui::WindowKind::Normal,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        window_min_size: Some(gpui::size(px(minimum.width), px(minimum.height))),
        ..Default::default()
    };
    let root = popup.clone();
    let task = cx.open_window(options, move |window, cx| {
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
                        if !this.pinned && !modal && cx.active_window().is_some_and(|active| active != own) {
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

impl Render for FindFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use jolt_ui::{button::Button, checkbox::CheckBox};
        // The panel, inside the root's border.
        let width = f32::from(window.viewport_size().width) - 2.;
        let header = self.render_header(width, window, cx);
        self.update_preview(window, cx);
        let results = self.results(window, cx);
        let theme = cx.theme();
        let selected = theme.color_or("SearchOption.selectedBackground", 0x43454A);
        let selected_hovered = theme.color_or("SearchOption.selectedHoveredBackground", 0x2F5EB9);
        let selected_pressed = theme.color_or("SearchOption.selectedPressedBackground", 0x2F5EB9);
        let fg = theme.color_or("Label.foreground", 0xD1D3D9);
        let field = self.text_area(0, selected, (selected_hovered, selected_pressed), fg, cx);
        let replace_field = self.replace.then(|| self.text_area(1, selected, (selected_hovered, selected_pressed), fg, cx));
        let has_hits = !self.hits.is_empty();
        // `myReplaceAllButton`, its tooltip `REPLACE_ALL`'s keystroke.
        let replace_all = self.replace.then(|| {
            let button = div().id("replace-all-tip").child(
                Button::new("replace-all", "Replace All")
                    .enabled(has_hits)
                    .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
            );
            jolt_ui::help_tooltip::HelpTooltip::new(replace_all_text()).install_on(button, "replace-all-tip", window, cx)
        });
        let theme = cx.theme();
        let bg = theme.color_or("Popup.background", 0x26282C);
        let (wrap_y, wrap_x) = TEXT_AREA_WRAPPER;
        // The scopes panel (`RowBuilder`: the toolbar, 26, the details' card).
        let scope_insets = scopes_insets(cx);
        let toolbar_height = jolt_ui::ActionButtonWithText::toggle_size("", &Self::scope_toggle(false, cx), window, cx).1;
        let toolbar_top = ((jolt_ui::combo_box::HEIGHT - toolbar_height) / 2.).floor();
        let toggles = Scope::ALL.into_iter().enumerate().map(|(i, (scope, label))| {
            let mnemonic = label.find('&');
            let text = label.replace('&', "");
            jolt_ui::ActionButtonWithText::new(("find-scope", i), text)
                .toggle(Self::scope_toggle(self.scope == scope, cx))
                .when_some(mnemonic, |button, index| button.mnemonic(index))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.scope = scope;
                    TextField::focus(&this.field, window, cx);
                    this.search(cx);
                }))
        });
        let details = match self.scope {
            Scope::Project => None,
            Scope::Module => Some(div().w(px(300.)).child(self.module.clone()).into_any_element()),
            Scope::Directory => Some(div().flex().child(div().flex_1().child(self.directory.clone())).into_any_element()),
            Scope::Custom => Some(div().w(px(300.)).child(self.custom_scope.clone()).into_any_element()),
        };
        let scopes = div()
            .flex()
            .flex_none()
            .items_center()
            .pt(scope_insets.top)
            .pb(scope_insets.bottom)
            .pl(scope_insets.left)
            .pr(scope_insets.right)
            .h(px(f32::from(scope_insets.top + scope_insets.bottom) + jolt_ui::combo_box::HEIGHT))
            // `RowBuilder`'s cells are `VerticalAlign.CENTER` in a `GridLayout`: offset by half the
            // room left, in whole pixels.
            .child(div().flex().flex_none().self_start().mt(px(toolbar_top)).children(toggles))
            .child(div().w(px(SCOPES_GAP)).flex_none())
            .child(div().flex_1().min_w_0().children(details));
        // The bottom panel (`MigLayout`): the check box, the navigation hint, glue, the OK hint and
        // the buttons, each `BUTTON_GAP_LEFT` less its insets after what precedes it.
        let bottom = bottom_insets(cx);
        let gap = (BUTTON_GAP_LEFT - 2. * jolt_ui::button::INSETS).max(0.);
        let disabled = theme.color_or("Label.disabledForeground", 0x6F737A);
        // MigLayout centers a component in its row by its whole-pixel offset, rounded
        // (`Math.round`); the row is as tall as the buttons.
        let row = jolt_ui::button::HEIGHT;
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
            .child(centered(jolt_ui::checkbox::HEIGHT).child(
                CheckBox::new("find-new-tab", "Open results in new tab", self.new_tab).on_toggle({
                    let this = cx.weak_entity();
                    move |on, _, cx| {
                        this.update(cx, |this, cx| {
                            this.new_tab = on;
                            cx.notify();
                        })
                        .ok();
                    }
                }),
            ))
            .child(div().flex_1())
            .child(
                div().flex_none().self_start().mt(hint_top).line_height(metrics.line_height()).text_color(disabled).child(ok_hint_text()),
            )
            .child(div().w(px(gap)))
            .child(Button::new("find-open-window", "Open in Find Window").enabled(has_hits).unported())
            .when_some(replace_all, |d, replace_all| {
                // `myReplaceSelectedButton`, the root pane's default button in the replace state.
                d.child(div().w(px(gap))).child(replace_all).child(div().w(px(gap))).child(
                    Button::new("replace-one", replace_selected_text(usize::from(has_hits)))
                        .default_button(true)
                        .enabled(has_hits)
                        .on_click(cx.listener(|this, _, _, cx| this.replace_selected(cx))),
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            // `PopupBorder.Factory.create(true, true)`: the root's border, a pixel wide.
            .border_1()
            .border_color(jolt_ui::popup_window::default_border(cx))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .on_action(cx.listener(Self::perform))
            .capture_key_down(cx.listener(Self::key_down))
            .capture_action(cx.listener(Self::shortcut_action))
            .child(header)
            .child(div().flex_none().px(px(wrap_x)).py(px(wrap_y)).child(field))
            // The replace area's wrapper, its border alone while the area is hidden.
            .child(div().flex_none().px(px(wrap_x)).py(px(wrap_y)).children(replace_field))
            .child(scopes)
            .child(div().flex_1().min_h_0().child(results))
            .child(footer)
            .children(self.history.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_text_skips_indent_and_cuts_long_lines_around_the_match() {
        let doc = Document::from_text("    let x = 1;");
        assert_eq!(snippet(&doc, 0, 8, 9), ["let ", "x", " = 1;"].map(String::from));
        // Over 200 characters: 40 before the match and 100 after, widened to whole words at both
        // ends when the match starts and ends with identifier characters.
        let line = format!("{}needle{}", "word ".repeat(50), " tail".repeat(40));
        let doc = Document::from_text(&line);
        let [before, matched, after] = snippet(&doc, 0, 250, 256);
        assert_eq!(matched, "needle");
        assert_eq!(before, &line[210..250]);
        // 100 after ends inside "tail", so the word's last letter is taken too.
        assert_eq!(after, &line[256..357]);
    }
    #[test]
    fn usage_offsets_follow_open_documents_and_file_mask() {
        let root = std::path::Path::new("/sample");
        let buffers = Buffers::from([
            (root.join("one.txt"), Arc::new(Document::from_text("é apple\r\nAPPLE"))),
            (root.join("two.rs"), Arc::new(Document::from_text("apple"))),
        ]);
        let search = Search::new("apple", SearchOptions::default()).unwrap().unwrap();
        let open: Vec<PathBuf> = buffers.keys().cloned().collect();
        let hits = scan(root, &buffers, &open, &search, true, "*.txt", MATCHES_LIMIT, &AtomicBool::new(false));
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[1].line, hits[1].start, hits[1].end), (1, 9, 14));
        assert_eq!(hits[0].snippet, ["é ", "apple", ""]);
        assert!(scan(root, &buffers, &open, &search, true, "", MATCHES_LIMIT, &AtomicBool::new(true)).is_empty());
    }
}
