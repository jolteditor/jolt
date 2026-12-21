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
use jolt_ui::{
    ActionButton, ActiveTheme, PerformAction,
    colored_text::{ColoredCell, Fragment},
    splitter::Splitter,
    text_field::TextField,
    uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list},
};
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
    Replace(Vec<FileChange>),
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

#[derive(Debug)]
struct Hit {
    path: Arc<PathBuf>,
    line: usize,
    start: usize,
    end: usize,
    stamp: u64,
    snippet: [String; 3],
}

fn snippet(doc: &Document, line: usize, start: usize, end: usize) -> [String; 3] {
    // Bound the copied context on long lines, as the usage renderer trims its text.
    let base = doc.char_index(line, 0);
    let a = start.saturating_sub(base);
    let b = end.saturating_sub(base).min(doc.line_len(line));
    let limit = 120;
    [doc.line_slice(line, a.saturating_sub(limit), a), doc.line_slice(line, a, b.min(a + limit)), doc.line_slice(line, b, b + limit)]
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

fn scan(root: &std::path::Path, buffers: &Buffers, search: &Search, open_only: bool, mask: &str, cancel: &AtomicBool) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut paths: Vec<_> = if open_only {
        buffers.keys().cloned().collect()
    } else {
        crate::search_everywhere::project_files(root).into_iter().map(|p| root.join(p)).collect()
    };
    paths.sort_unstable();
    paths.dedup();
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
        if cancel.load(Ordering::Relaxed) || hits.len() >= MATCHES_LIMIT {
            break;
        }
        if !masks.is_empty() && !masks.iter().any(|m| m.is_match(&path.file_name().unwrap_or_default().to_string_lossy())) {
            continue;
        }
        let Some(doc) = load(&path, buffers) else { continue };
        let path = Arc::new(path);
        let matches = search.find_all(&doc, MATCHES_LIMIT - hits.len());
        if matches.is_empty() {
            continue;
        }
        let stamp = stamp(&doc);
        for (start, end) in matches {
            let line = doc.position_of(start).0;
            hits.push(Hit { stamp, path: path.clone(), line, start, end, snippet: snippet(&doc, line, start, end) });
        }
    }
    hits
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
    confirm: bool,
    root: PathBuf,
    buffers: Arc<Buffers>,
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
    status: String,
    selected: usize,
    scroll: UniformListScrollHandle,
    preview_scroll: UniformListScrollHandle,
    preview: Option<Arc<Document>>,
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
        buffers: Buffers,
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
        replacement.update(cx, |f, _| f.set_placeholder("Replace"));
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.claim_keys(&["up", "down"]);
            field
        });
        // `SearchTextArea`'s text area: its first line at the top, its empty text while unfocused.
        field.update(cx, |f, cx| {
            f.set_placeholder("Search");
            f.set_style(jolt_ui::text_field::TextFieldStyle {
                top_aligned: true,
                placeholder: jolt_ui::text_field::PlaceholderShows::Unfocused,
                ..jolt_ui::form::field_style(cx)
            });
        });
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
        cx.subscribe(&replacement, |this, _, _, cx| {
            this.confirm = false;
            cx.notify()
        })
        .detach();
        cx.subscribe(&field, |this, _, _, cx| this.search(cx)).detach();
        for combo in [&mask, &directory] {
            if let Some(editor) = combo.read(cx).editor().cloned() {
                cx.subscribe(&editor, |this, _, _, cx| this.search(cx)).detach();
            }
        }
        TextField::focus(&field, window, cx);
        let mut panel = Self {
            history: Default::default(),
            replace,
            replacement,
            directory,
            module,
            custom_scope,
            scope: if directory_root.is_some() { Scope::Directory } else { Scope::Project },
            confirm: false,
            root,
            buffers: Arc::new(buffers),
            field,
            mask,
            mask_on: false,
            options: SearchOptions { regex: multiline, ..Default::default() },
            pinned: false,
            new_tab: false,
            hits: Arc::default(),
            status: String::new(),
            selected: 0,
            scroll: Default::default(),
            preview_scroll: Default::default(),
            preview: None,
            cancel: Arc::default(),
            job: None,
            preview_job: None,
        };
        panel.search(cx);
        panel
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.confirm = false;
        self.job = None;
        self.preview_job = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.selected = 0;
        self.hits = Arc::default();
        self.preview = None;
        self.status.clear();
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
        let root = if self.scope == Scope::Directory {
            let path = self.root.join(self.directory.read(cx).selected_text(cx).as_ref());
            let Some(dir) = path.canonicalize().ok().filter(|p| p.is_dir() && self.root.canonicalize().is_ok_and(|r| p.starts_with(r)))
            else {
                self.status = "Choose a directory in this project".into();
                return;
            };
            dir
        } else {
            self.root.clone()
        };
        let buffers = self.buffers.clone();
        let open_only = false;
        let mask = if self.mask_on { self.mask.read(cx).selected_text(cx).to_string() } else { String::new() };
        let cancel = self.cancel.clone();
        self.job = Some(cx.spawn(async move |this, cx| {
            // FindPopupPanel.myPreviewUpdater coalesces document changes for 50ms.
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let hits = cx.background_spawn(async move { scan(&root, &buffers, &search, open_only, &mask, &cancel) }).await;
            this.update(cx, |this, cx| {
                let files = hits.chunk_by(|a, b| a.path == b.path).count();
                this.status = match hits.len() {
                    0 => "Nothing found".into(),
                    n => format!(
                        "{n}{} {} in {files} {}",
                        if n == MATCHES_LIMIT { "+" } else { "" },
                        if n == 1 { "match" } else { "matches" },
                        if files == 1 { "file" } else { "files" }
                    ),
                };
                this.hits = Arc::new(hits);
                this.select(0, cx);
            })
            .ok();
        }));
    }

    fn remember(&self, cx: &mut App) {
        jolt_editor::FindHistory::remember(0, self.field.read(cx).text().to_owned(), cx);
        if self.replace {
            jolt_editor::FindHistory::remember(1, self.replacement.read(cx).text().to_owned(), cx);
        }
    }
    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        cx.notify();
        self.selected = index;
        let Some(hit) = self.hits.get(index) else { return };
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        let path = hit.path.clone();
        let line = hit.line;
        self.preview = None;
        let buffers = self.buffers.clone();
        self.preview_job = Some(cx.spawn(async move |this, cx| {
            let doc = cx.background_spawn(async move { load(&path, &buffers) }).await;
            this.update(cx, |this, cx| {
                this.preview = doc;
                this.preview_scroll.scroll_to_item(line, ScrollStrategy::Center);
                cx.notify();
            })
            .ok();
        }));
    }

    fn replace_hits(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        if all && !self.confirm {
            self.confirm = true;
            cx.notify();
            return;
        }
        let Some(Ok(search)) = Search::new(self.field.read(cx).text(), self.options) else { return };
        let replacement = self.replacement.read(cx).text().to_owned();
        let hits = if all { &self.hits[..] } else { &self.hits[self.selected..=self.selected] };
        let mut changes = Vec::new();
        // ReplaceInProjectManager.replaceUsage revalidates the original match.
        // Reject the whole request on a changed document, before touching a buffer.
        for group in hits.chunk_by(|a, b| a.path == b.path) {
            let first = &group[0];
            let Some(doc) = load(&first.path, &self.buffers).filter(|d| stamp(d) == first.stamp) else {
                self.hits = Arc::default();
                self.status = "File changed. Run search again.".into();
                cx.notify();
                return;
            };
            let mut text = String::new();
            let mut end = first.start;
            for hit in group {
                text.push_str(&doc.text(end, hit.start));
                text.push_str(&search.replacement(&doc, hit.start, hit.end, &replacement));
                end = hit.end;
            }
            changes.push(FileChange { path: (*first.path).clone(), stamp: first.stamp, start: first.start, end, text });
        }
        self.remember(cx);
        cx.emit(FindEvent::Replace(changes));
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
            "EditorEnter" if self.replace => self.replace_hits(false, cx),
            "EditorTab" if self.replace => TextField::focus(&self.replacement, window, cx),
            "EditorEnter" => self.open(cx),
            "EditorDown" | "FindNext" => self.select((self.selected + 1).min(self.hits.len().saturating_sub(1)), cx),
            "EditorUp" | "FindPrevious" => self.select(self.selected.saturating_sub(1), cx),
            _ => {}
        }
    }

    fn results(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(hit) = self.hits.get(self.selected) else {
            // `showEmptyText`: the table's status text, centered (`setShowAboveCenter(false)`);
            // FindBundle `message.type.search.query` before anything is asked for.
            let text = if self.field.read(cx).text().is_empty() && !self.mask_on {
                "Type search query to find in files".to_owned()
            } else {
                self.status.clone()
            };
            return jolt_ui::size_aware(move |size, window, cx| {
                jolt_ui::status_text::status_text(text.into(), size.map(f32::from), false, window, cx)
            })
            .into_any_element();
        };
        let _ = window;
        let root = self.root.clone();
        let hits = self.hits.clone();
        let selected = self.selected;
        let owner = cx.entity().downgrade();
        let rows = uniform_list("usages", hits.len(), move |range, _, cx| {
            let t = cx.theme();
            let fg = t.color_or("Label.foreground", 0xD1D3D9);
            let sub = t.color_or("Component.infoForeground", 0x868A91);
            let height = jolt_ui::current_theme::list::row_height(t);
            range
                .map(|i| {
                    let item = &hits[i];
                    let path = item.path.strip_prefix(&root).unwrap_or(&item.path);
                    let text = ColoredCell::new(f32::from(height))
                        .append_all(item.snippet.iter().enumerate().map(|(n, s)| Fragment::new(s.clone(), fg).search_match(n == 1)));
                    let owner = owner.clone();
                    // Popup.Selection left/right and inner insets.
                    div()
                        .id(("usage", i))
                        .h(height)
                        .px(px(8.))
                        .child(
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .px(px(8.))
                                .rounded(px(4.))
                                .when(i == selected, |row| row.bg(t.color_or("List.selectionBackground", 0x2E436E)))
                                .child(div().flex_1().h_full().min_w_0().overflow_hidden().child(text))
                                .child(div().text_color(sub).whitespace_nowrap().child(format!("{}:{}", path.display(), item.line + 1))),
                        )
                        .on_mouse_down(gpui::MouseButton::Left, move |event, _, cx| {
                            owner
                                .update(cx, |this, cx| {
                                    this.select(i, cx);
                                    if event.click_count == 2 {
                                        this.open(cx)
                                    }
                                })
                                .ok();
                            cx.stop_propagation();
                        })
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .size_full();
        let title = hit.path.strip_prefix(&self.root).unwrap_or(&hit.path).display().to_string();
        let preview = self.preview.clone().map(|doc| {
            let start = hit.start;
            let end = hit.end;
            uniform_list("find-preview", doc.line_count(), move |range, _, cx| {
                let theme = cx.theme();
                let metrics = jolt_editor::metrics::EditorMetrics::new(
                    &theme.editor_font_family,
                    theme.editor_font_size,
                    theme.editor_line_spacing.unwrap_or(jolt_editor::metrics::DEFAULT_LINE_SPACING),
                    cx,
                );
                let bg = theme.scheme_color("SELECTION_BACKGROUND").unwrap_or_else(|| theme.color_or("List.selectionBackground", 0x2E436E));
                let fg = jolt_ui::current_theme::editor::foreground(theme);
                range
                    .map(|line| {
                        let base = doc.char_index(line, 0);
                        let a = start.saturating_sub(base);
                        let b = end.saturating_sub(base);
                        let pieces = [doc.line_slice(line, 0, a), doc.line_slice(line, a, b), doc.line_slice(line, b, usize::MAX)];
                        div()
                            .h(metrics.line_height_px())
                            .line_height(metrics.line_height_px())
                            .flex()
                            .whitespace_nowrap()
                            .font(gpui::font(theme.editor_font_family.clone()))
                            .text_size(theme.editor_font_size)
                            .text_color(fg)
                            .child(div().px(px(8.)).text_color(theme.scheme_color("LINE_NUMBERS_COLOR").unwrap_or(fg)).child(format!(
                                "{:>width$}",
                                line + 1,
                                width = doc.line_count().to_string().len()
                            )))
                            .children(pieces.into_iter().enumerate().map(|(i, s)| div().when(i == 1, |d| d.bg(bg)).child(s)))
                    })
                    .collect()
            })
            .track_scroll(&self.preview_scroll)
            .size_full()
        });
        let pane = div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().px(px(20.)).child(title))
            .child(div().flex_1().min_h_0().bg(jolt_ui::current_theme::editor::background(cx.theme())).children(preview));
        // FindPopupPanel.myPreviewSplitter
        Splitter::new("find-preview-splitter", true, 0.33, rows, pane).into_any_element()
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
        let info: gpui::SharedString = if self.hits.is_empty() { "".into() } else { self.status.clone().into() };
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
                    .child(ActionButton::new("find-filter", "expui/general/filter.svg").unported()),
            )
            .child(div().absolute().left(px(pin_x)).top(px(button_y)).child(
                ActionButton::new("find-pin", "expui/general/pin.svg").on_click(cx.listener(|this, _, _, cx| {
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
        // `getArrowButtonPreferredSize`: the arrow area and the right inset; the editor
        // (`BorderlessTextField`), its text and the caret's pixel (`BasicTextUI`).
        let button = theme.int("Component.arrowAreaWidth", 23) as f32 + jolt_ui::combo_box::INSETS;
        let editor = width(&text) + 1.;
        let parts = editor + button;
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
        let bottom_width = f32::from(bottom.left + bottom.right)
            + CheckBox::width("Open results in new tab", window, cx)
            + width("⌘↩", &font)
            + gap
            + Button::width("Open in Find Window", window, cx);
        let bottom_height = f32::from(bottom.top + bottom.bottom) + jolt_ui::button::HEIGHT;
        let results = 1. + jolt_ui::table::Table::row_height(cx) * 4. + RESULTS_BOTTOM;
        gpui::size(
            header_width.max(search_width).max(scopes_width).max(bottom_width),
            header_height + search_height + 2. * wrap_y + scopes_height + results + bottom_height,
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
        kind: gpui::WindowKind::PopUp,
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
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() && !this.pinned {
                    cx.emit(FindEvent::Close);
                }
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
        let results = self.results(window, cx);
        let theme = cx.theme();
        let bg = theme.color_or("Popup.background", 0x26282C);
        let selected = theme.color_or("SearchOption.selectedBackground", 0x43454A);
        let selected_hovered = theme.color_or("SearchOption.selectedHoveredBackground", 0x2F5EB9);
        let selected_pressed = theme.color_or("SearchOption.selectedPressedBackground", 0x2F5EB9);
        let fg = theme.color_or("Label.foreground", 0xD1D3D9);
        // `SearchTextArea`, in the border `configureTextAreaComponent` gives it (5, 3).
        let frame = jolt_ui::search_text_area::Frame { top: 5., left: 3., bottom: 5., right: 3. };
        let history = ActionButton::new("find-history", "expui/inline/searchHistory.svg")
            .help(jolt_ui::search_text_area::history_tooltip(true, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                let field = this.field.clone();
                jolt_editor::FindHistory::show(this, |a| &mut a.history, 0, field, window, cx);
            }));
        // `NewLineAction`: multiline search isn't ported.
        let new_line =
            ActionButton::new("find-new-line", "expui/inline/newLine.svg").help(jolt_ui::search_text_area::new_line_tooltip(cx)).unported();
        use jolt_ui::search_text_area::{FieldBorder, SearchTextArea, Style};
        // `FindPopupPanel` doesn't turn islands on; its icons panel is laid out once, keeping the
        // clear button's room.
        let style = Style { islands: false, border: FieldBorder::SearchArea, reserve_clear: true };
        let clear = (!self.field.read(cx).text().is_empty()).then(|| SearchTextArea::clear_button("find-clear", self.field.clone()));
        let mut field = SearchTextArea::new(
            "find-field",
            self.field.clone(),
            frame,
            style,
            SearchTextArea::button(history),
            SearchTextArea::button(new_line),
        )
        .clear(clear);
        for (i, (icon, active, key)) in [
            ("expui/inline/matchCase.svg", self.options.case_sensitive, "find.popup.case.sensitive"),
            ("expui/inline/exactWords.svg", self.options.whole_words, "find.whole.words"),
            ("expui/inline/regex.svg", self.options.regex, "find.regex"),
        ]
        .into_iter()
        .enumerate()
        {
            let help = jolt_ui::search_text_area::option_tooltip(key, cx);
            field = field.extra(
                SearchTextArea::button(ActionButton::new(("find-option", i), icon))
                    .help(help)
                    .selected(active, selected, fg)
                    .selected_states(selected_hovered, selected_pressed)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let option = match i {
                            0 => &mut this.options.case_sensitive,
                            1 => &mut this.options.whole_words,
                            _ => &mut this.options.regex,
                        };
                        *option = !*option;
                        TextField::focus(&this.field, window, cx);
                        this.search(cx);
                    })),
            );
        }
        let (wrap_y, wrap_x) = TEXT_AREA_WRAPPER;
        // The scopes panel (`RowBuilder`: the toolbar, 26, the details' card).
        let scope_insets = scopes_insets(cx);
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
            .child(div().flex().flex_none().children(toggles))
            .child(div().w(px(SCOPES_GAP)).flex_none())
            .child(div().flex_1().min_w_0().children(details));
        // The bottom panel (`MigLayout`): the check box, the navigation hint, glue, the OK hint and
        // the buttons, each `BUTTON_GAP_LEFT` less its insets after what precedes it.
        let bottom = bottom_insets(cx);
        let gap = (BUTTON_GAP_LEFT - 2. * jolt_ui::button::INSETS).max(0.);
        let disabled = theme.color_or("Label.disabledForeground", 0x6F737A);
        let has_hits = !self.hits.is_empty();
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .pt(bottom.top)
            .pb(bottom.bottom)
            .pl(bottom.left)
            .pr(bottom.right)
            .bg(theme.color_chain(&["Popup.Advertiser.background", "SearchEverywhere.Advertiser.background"], 0x26282C))
            .child(CheckBox::new("find-new-tab", "Open results in new tab", self.new_tab).on_toggle({
                let this = cx.weak_entity();
                move |on, _, cx| {
                    this.update(cx, |this, cx| {
                        this.new_tab = on;
                        cx.notify();
                    })
                    .ok();
                }
            }))
            .child(div().flex_1())
            .child(div().text_color(disabled).child("⌘↩"))
            .child(div().w(px(gap)))
            .child(Button::new("find-open-window", "Open in Find Window").enabled(has_hits).unported())
            .when(self.replace, |d| {
                d.child(div().w(px(gap)))
                    .child(
                        Button::new("replace-all", "Replace All")
                            .enabled(has_hits && self.hits.len() < MATCHES_LIMIT)
                            .on_click(cx.listener(|this, _, _, cx| this.replace_hits(true, cx))),
                    )
                    .child(div().w(px(gap)))
                    .child(
                        Button::new("replace-one", "Replace")
                            .enabled(has_hits)
                            .on_click(cx.listener(|this, _, _, cx| this.replace_hits(false, cx))),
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
            .child(header)
            .child(div().flex_none().px(px(wrap_x)).py(px(wrap_y)).child(field))
            // The replace area's wrapper, its border alone while the area is hidden.
            .child(
                div().flex_none().px(px(wrap_x)).py(px(wrap_y)).when(self.replace, |d| {
                    d.child(div().h(jolt_ui::current_theme::list::row_height(theme)).child(self.replacement.clone()))
                }),
            )
            .child(scopes)
            .child(div().flex_1().min_h_0().pb(px(RESULTS_BOTTOM)).child(results))
            .child(footer)
            .children(self.history.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_offsets_follow_open_documents_and_file_mask() {
        let root = std::path::Path::new("/sample");
        let buffers = Buffers::from([
            (root.join("one.txt"), Arc::new(Document::from_text("é apple\r\nAPPLE"))),
            (root.join("two.rs"), Arc::new(Document::from_text("apple"))),
        ]);
        let search = Search::new("apple", SearchOptions::default()).unwrap().unwrap();
        let hits = scan(root, &buffers, &search, true, "*.txt", &AtomicBool::new(false));
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[1].line, hits[1].start, hits[1].end), (1, 9, 14));
        assert_eq!(hits[0].snippet, ["é ", "apple", ""]);
        assert!(scan(root, &buffers, &search, true, "", &AtomicBool::new(true)).is_empty());
    }
}
