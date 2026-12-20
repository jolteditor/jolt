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

pub(super) struct FindFiles {
    replace: bool,
    history: jolt_ui::popup_menu::ContextMenu,
    replacement: Entity<TextField>,
    directory: Entity<TextField>,
    in_directory: bool,
    confirm: bool,
    root: PathBuf,
    buffers: Arc<Buffers>,
    field: Entity<TextField>,
    mask: Entity<TextField>,
    mask_on: bool,
    options: SearchOptions,
    open_only: bool,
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
        let directory = cx.new(TextField::new);
        directory.update(cx, |f, cx| f.set_text(&directory_root.as_ref().unwrap_or(&root).display().to_string(), cx));
        let replacement = cx.new(TextField::new);
        replacement.update(cx, |f, _| f.set_placeholder("Replace"));
        let field = cx.new(TextField::new);
        // `SearchTextArea`'s text area: its first line at the top, its empty text while unfocused.
        field.update(cx, |f, cx| {
            f.set_placeholder("Search");
            f.set_style(jolt_ui::text_field::TextFieldStyle {
                top_aligned: true,
                placeholder: jolt_ui::text_field::PlaceholderShows::Unfocused,
                ..jolt_ui::form::field_style(cx)
            });
        });
        let mask = cx.new(TextField::new);
        // The shared single-line field can also show a multiline selection as a
        // literal regex. Keep Windows and Unix line breaks interchangeable.
        let multiline = query.contains(['\n', '\r']);
        let query = if multiline {
            query.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(regex::escape).collect::<Vec<_>>().join(r"\r?\n")
        } else {
            query
        };
        field.update(cx, |f, cx| f.set_text(&query, cx));
        mask.update(cx, |f, cx| {
            f.set_placeholder("*.java");
            f.set_enabled(false, cx);
        });
        cx.subscribe(&replacement, |this, _, _, cx| {
            this.confirm = false;
            cx.notify()
        })
        .detach();
        for input in [&field, &mask, &directory] {
            cx.subscribe(input, |this, _, _, cx| this.search(cx)).detach();
        }
        TextField::focus(&field, window, cx);
        let mut panel = Self {
            history: Default::default(),
            replace,
            replacement,
            directory,
            in_directory: directory_root.is_some(),
            confirm: false,
            root,
            buffers: Arc::new(buffers),
            field,
            mask,
            mask_on: false,
            options: SearchOptions { regex: multiline, ..Default::default() },
            open_only: false,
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
        let root = if self.in_directory {
            let path = self.root.join(self.directory.read(cx).text());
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
        let open_only = self.open_only;
        let mask = if self.mask_on { self.mask.read(cx).text().to_owned() } else { String::new() };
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

    fn results(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(hit) = self.hits.get(self.selected) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().color_or("Component.infoForeground", 0x868A91))
                .child(self.status.clone())
                .into_any_element();
        };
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

impl Render for FindFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use jolt_ui::{button::Button, checkbox::CheckBox};
        let results = self.results(cx);
        let theme = cx.theme();
        let bg = theme.color_or("Popup.background", 0x26282C);
        let border = theme.color_or("Separator.separatorColor", 0x33353B);
        let muted = theme.color_or("Component.infoForeground", 0x868A91);
        let selected = theme.color_or("SearchOption.selectedBackground", 0x43454A);
        let fg = theme.color_or("Label.foreground", 0xD1D3D9);
        let (panel, _) = jolt_ui::popup_menu::popup_frame(bg, cx);
        // FindPopupPanel starts with the preferred footer width plus the hidden
        // loading icon. The initial dialog scales that by 1.15. JBUI.CurrentTheme
        // FindPopup.bottomPanelInsets and ComplexPopup.headerInsets below.
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let measure = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, theme.ui_font_size, window));
        let preferred = CheckBox::width("Open results in new tab", window, cx)
            + measure("Use ⌘G and ⇧⌘G to select usages")
            + measure("⌘↩")
            + Button::width("Open in Find Window", window, cx)
            + 2. * 18.
            + 26.;
        let size = window.viewport_size();
        let width = px(((preferred + 24.) * 1.15).floor()).min(size.width);
        let row = jolt_ui::current_theme::list::row_height(theme);
        let label = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).line_height();
        // Four result rows and fifteen preview lines. FindPopupPanel doubles
        // panel height before the first-show 1.5 multiplier, bounded here by the frame.
        let y = px(135.).min(size.height / 3.);
        let height = ((row * 4. + px(1.) + label * 15.) * 2. * 1.5).min(size.height - y);
        let x = ((size.width - px(preferred)) / 2.).min(size.width - width).max(px(0.));
        // `SearchTextArea`, in the border `configureTextAreaComponent` gives it (5, 3).
        let frame = jolt_ui::search_text_area::Frame { top: 5., left: 3., bottom: 5., right: 3. };
        let history = ActionButton::new("find-history", "expui/inline/searchHistory.svg").help(history_tooltip(true, cx)).on_click(
            cx.listener(|this, _, window, cx| {
                let field = this.field.clone();
                jolt_editor::FindHistory::show(this, |a| &mut a.history, 0, field, window, cx);
            }),
        );
        // `NewLineAction`: multiline search isn't ported.
        let new_line = ActionButton::new("find-new-line", "expui/inline/newLine.svg").help(new_line_tooltip(cx)).unported();
        let mut field = jolt_ui::search_text_area::SearchTextArea::new("find-field", self.field.clone(), frame, history, new_line);
        for (i, (icon, active, key)) in [
            ("expui/inline/matchCase.svg", self.options.case_sensitive, "find.popup.case.sensitive"),
            ("expui/inline/exactWords.svg", self.options.whole_words, "find.whole.words"),
            ("expui/inline/regex.svg", self.options.regex, "find.regex"),
        ]
        .into_iter()
        .enumerate()
        {
            let help = option_tooltip(key, cx);
            field = field.extra(ActionButton::new(("find-option", i), icon).help(help).selected(active, selected, fg).on_click(
                cx.listener(move |this, _, window, cx| {
                    let option = match i {
                        0 => &mut this.options.case_sensitive,
                        1 => &mut this.options.whole_words,
                        _ => &mut this.options.regex,
                    };
                    *option = !*option;
                    TextField::focus(&this.field, window, cx);
                    this.search(cx);
                }),
            ));
        }
        let mask_toggle = cx.listener(|this, on: &bool, window, cx| {
            this.mask_on = *on;
            this.mask.update(cx, |f, cx| f.set_enabled(*on, cx));
            TextField::focus(if *on { &this.mask } else { &this.field }, window, cx);
            this.search(cx);
        });
        let header = div()
            .flex()
            .items_center()
            .pl(px(20.))
            .pr(px(15.))
            .pt(px(13.))
            .pb(px(11.))
            .border_b_1()
            .border_color(border)
            .child(div().font_weight(gpui::FontWeight::BOLD).child(if self.replace { "Replace in Files" } else { "Find in Files" }))
            .child(div().flex_1())
            .child(CheckBox::new("mask", "File mask:", self.mask_on).on_toggle(move |on, window, cx| mask_toggle(&on, window, cx)))
            .child(
                div()
                    .w(px(measure("*.java") + 2. * 24.))
                    .h(row)
                    .ml(px(8.))
                    .border_1()
                    .border_color(border)
                    .px(px(6.))
                    .child(self.mask.clone()),
            );
        let scopes = div()
            .flex()
            .items_center()
            .px(px(20.))
            .py(px(4.))
            .children([(false, "In Project"), (false, "Directory"), (true, "Open Files")].into_iter().map(|(open, label)| {
                div()
                    .id(label)
                    .h(row)
                    .px(px(6.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .when(open == self.open_only && self.in_directory == (label == "Directory"), |d| d.bg(selected))
                    .hover(|s| s.bg(selected))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.in_directory = label == "Directory";
                        this.open_only = open;
                        TextField::focus(&this.field, window, cx);
                        this.search(cx);
                    }))
            }))
            .child(div().flex_1())
            .when(!self.hits.is_empty(), |d| d.child(div().text_color(muted).child(self.status.clone())));
        let footer = div()
            .flex()
            .items_center()
            .px(px(18.))
            .py(px(5.))
            .border_t_1()
            .border_color(border)
            .child(div().flex_1().text_color(muted).child("Use ⌘G and ⇧⌘G to select usages"))
            .when(self.replace, |d| {
                d.child(
                    Button::new("replace-one", "Replace")
                        .enabled(!self.hits.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.replace_hits(false, cx))),
                )
                .child(
                    Button::new(
                        "replace-all",
                        if self.confirm { format!("Confirm {} replacements", self.hits.len()) } else { "Replace All".to_owned() },
                    )
                    .enabled(!self.hits.is_empty() && self.hits.len() < MATCHES_LIMIT)
                    .on_click(cx.listener(|this, _, _, cx| this.replace_hits(true, cx))),
                )
            })
            .child(Button::new("open-match", "Open").enabled(!self.hits.is_empty()).on_click(cx.listener(|this, _, _, cx| this.open(cx))));
        panel
            .absolute()
            .left(x)
            .top(y)
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::perform))
            .child(header)
            // `wrapTextAreaComponent`: `JBUI.Borders.empty(2, 5)` around the field.
            .child(div().px(px(5.)).py(px(2.)).flex_none().child(field))
            .when(self.replace, |d| {
                d.child(
                    div()
                        .mx(px(12.))
                        .px(px(6.))
                        .h(row)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .child(div().flex_1().child(self.replacement.clone()))
                        .child(
                            ActionButton::new("replace-history", "expui/inline/searchHistory.svg")
                                .help(history_tooltip(false, cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let field = this.replacement.clone();
                                    jolt_editor::FindHistory::show(this, |a| &mut a.history, 1, field, window, cx);
                                })),
                        ),
                )
            })
            .child(scopes)
            .when(self.in_directory, |d| {
                d.child(div().mx(px(20.)).px(px(6.)).h(row).border_1().border_color(border).child(self.directory.clone()))
            })
            .child(div().flex_1().min_h_0().child(results))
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

/// `SearchTextArea.ShowHistoryAction`: FindBundle's text, with Show Search History's shortcuts.
fn history_tooltip(search: bool, cx: &App) -> jolt_ui::help_tooltip::HelpTooltip {
    let key = if search { "find.search.history" } else { "find.replace.history" };
    let text = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    jolt_ui::help_tooltip::HelpTooltip::new(text).shortcut(jolt_ui::popup_menu::ActionShortcuts::text("ShowSearchHistory", cx))
}

/// `FindPopupPanel.MySwitchStateToggleAction`: FindBundle's text, its mnemonic as its shortcut
/// (`KeymapUtil.getShortcutsForMnemonicCode`: Control and Option with the letter on macOS), and
/// the description `SearchTextArea.setExtraActions` gives the field's buttons.
fn option_tooltip(key: &str, cx: &App) -> jolt_ui::help_tooltip::HelpTooltip {
    let text = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default();
    let mnemonic = text.find('&').and_then(|i| text[i + 1..].chars().next()).map(|c| c.to_ascii_lowercase().to_string());
    let shortcut = mnemonic.map(|key| jolt_ui::popup_menu::mac_shortcut_text(&[(true, true, false, false, key.as_str())]).into());
    let description = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", "find.embedded.buttons.description", &[], cx);
    let mut tooltip = jolt_ui::help_tooltip::HelpTooltip::new(text.replacen('&', "", 1)).shortcut(shortcut);
    if let Some(description) = description {
        tooltip = tooltip.description(description);
    }
    // The regex option links to the expressions' help (`RegExHelpPopup`, not ported).
    if key == "find.regex"
        && let Some(link) = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", "find.regex.help.link", &[], cx)
    {
        tooltip = tooltip.link(link, None);
    }
    tooltip
}

/// `SearchTextArea.NewLineAction`: FindBundle's text, and its keystroke, Shift with Command on
/// macOS and Control elsewhere and Enter (`getNewLineKeystroke`).
fn new_line_tooltip(cx: &App) -> jolt_ui::help_tooltip::HelpTooltip {
    let text = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", "find.new.line", &[], cx).unwrap_or_default();
    let mac = cfg!(target_os = "macos");
    let shortcut = jolt_ui::popup_menu::mac_shortcut_text(&[(!mac, false, true, mac, "enter")]);
    jolt_ui::help_tooltip::HelpTooltip::new(text).shortcut(Some(shortcut.into()))
}
