// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView-impl/src/com/intellij/usages/impl/UsagePreviewPanel.kt
// - platform/lang-impl/src/com/intellij/ui/preview/DescriptorPreview.kt

//! The preview of the selected usages (`UsagePreviewPanel`), in Find in Files' popup and in the
//! Find tool window, and of Search Everywhere's selected result: an editor on their file, the usages highlighted and the first centered, or
//! what to do to see one. Also the preview of the selected bookmark (`DescriptorPreview`).

use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Focusable as _, IntoElement, Render, Task, WeakEntity, Window, div, prelude::*};
use jolt_editor::markup::ADDITIONAL_SYNTAX_LAYER;
use jolt_editor::search::Search;
use jolt_editor::{Document, DocumentChange, Editor};
use jolt_ui::ActiveTheme as _;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::EditorArea;
use crate::find_files::Buffers;
use crate::read_only_status::{FileAccess, ReadonlyStatusHandler};

/// A usage that is its whole file (`UsageInfo(psiFile)`), however long that is.
pub(crate) const WHOLE_FILE: (usize, usize) = (0, usize::MAX);

/// What to preview (`cannotPreviewMessage`).
#[derive(Clone, Default, PartialEq)]
pub(crate) enum Previewed {
    #[default]
    Nothing,
    /// Nothing has been selected yet to preview: the panel's own empty text.
    NotYet,
    /// Something that can't be previewed.
    Unavailable,
    /// Usages in several files.
    Several,
    /// Problems in several files.
    SeveralProblems,
    /// Usages in one file, by their places in it.
    Usages(Arc<MachinePathBuf>, Vec<(usize, usize)>),
    /// A file, at a line of it if there is one (`OpenFileDescriptor`).
    Place(Arc<MachinePathBuf>, Option<usize>),
}

impl Previewed {
    /// The usages at `places`, in their order.
    pub fn new(places: impl IntoIterator<Item = (Arc<MachinePathBuf>, (usize, usize))>) -> Self {
        let mut places = places.into_iter();
        let Some((path, first)) = places.next() else { return Self::Nothing };
        let mut ranges = vec![first];
        for (other, range) in places {
            if other != path {
                return Self::Several;
            }
            ranges.push(range);
        }
        Self::Usages(path, ranges)
    }

    fn path(&self) -> Option<&Arc<MachinePathBuf>> {
        match self {
            Self::Usages(path, _) | Self::Place(path, _) => Some(path),
            _ => None,
        }
    }

    fn usages(&self) -> &[(usize, usize)] {
        match self {
            Self::Usages(_, usages) => usages,
            _ => &[],
        }
    }
}

/// The search and the replace text whose result the balloon shows (`myCachedSearchPattern`,
/// `myCachedReplaceString`).
#[derive(Clone)]
pub(crate) struct Replacement {
    pub search: Arc<Search>,
    pub text: String,
}

impl PartialEq for Replacement {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.search, &other.search) && self.text == other.text
    }
}

/// `UIUtil.LARGE_VGAP`.
const VIEWER_INSET: f32 = 12.;

/// How the panel shows the text.
#[derive(Clone, Copy, PartialEq)]
enum PreviewKind {
    /// In an editor that edits the file's document (`isEditor`).
    Editor,
    /// In one that only shows it (`setRendererMode`), over the popups' background.
    Renderer,
    /// In a viewer, without a line marker area.
    Viewer,
    /// In a viewer that fills the panel (`DescriptorPreview.preparePreviewEditor`).
    Descriptor,
}

pub(crate) struct UsagePreview {
    kind: PreviewKind,
    /// The editors whose documents the preview edits.
    area: WeakEntity<EditorArea>,
    previewed: Previewed,
    replacement: Option<Replacement>,
    /// The usages' document, once read.
    document: Option<Arc<Document>>,
    /// The editor and its document, and what it was last given.
    editor: Option<(Arc<Document>, Entity<Editor>)>,
    shown: Option<Previewed>,
    shown_replacement: Option<(Previewed, Replacement)>,
    /// The problems that the editor shows, the file's markup being all its editors'.
    problems: std::rc::Rc<Vec<jolt_editor::Diagnostic>>,
    job: Option<Task<()>>,
    /// The reading of the editor's change markers.
    markers: Option<Task<()>>,
    /// Shows the file's bookmarks as they change.
    bookmarks: Option<gpui::Subscription>,
}

impl UsagePreview {
    pub fn new(area: WeakEntity<EditorArea>) -> Self {
        Self {
            kind: PreviewKind::Editor,
            area,
            previewed: Previewed::Nothing,
            replacement: None,
            document: None,
            editor: None,
            shown: None,
            shown_replacement: None,
            problems: Default::default(),
            job: None,
            markers: None,
            bookmarks: None,
        }
    }

    /// A panel that waits for the first selection.
    pub fn before_selection(area: WeakEntity<EditorArea>) -> Self {
        Self { previewed: Previewed::NotYet, ..Self::new(area) }
    }

    /// The preview of `SePopupContentPane.createUsagePreviewPanel`, whose editors are renderers.
    pub fn renderer(area: WeakEntity<EditorArea>) -> Self {
        Self { kind: PreviewKind::Renderer, ..Self::new(area) }
    }

    /// `DescriptorPreview`, for a [`Previewed::Place`].
    pub fn descriptor(area: WeakEntity<EditorArea>) -> Self {
        Self { kind: PreviewKind::Descriptor, ..Self::new(area) }
    }

    /// A panel made without `isEditor`, whose editors are viewers.
    pub fn viewer(area: WeakEntity<EditorArea>) -> Self {
        Self { kind: PreviewKind::Viewer, ..Self::new(area) }
    }

    /// Previews other usages (`updateLayout`): their file is read, the same file's editor staying
    /// meanwhile; without one file to show the editor goes (`releaseEditor`).
    pub fn show(&mut self, previewed: Previewed, buffers: Arc<Buffers>, cx: &mut Context<Self>) {
        cx.notify();
        self.previewed = previewed;
        let Some(path) = self.previewed.path().cloned() else {
            (self.document, self.editor, self.shown, self.job) = (None, None, None, None);
            return;
        };
        if self.shown.as_ref().and_then(Previewed::path) != Some(&path) {
            self.document = None;
        }
        let document = buffers.load(&path, cx);
        self.job = Some(cx.spawn(async move |this, cx| {
            let document = document.await;
            this.update(cx, |this, cx| {
                // A file read again keeps its editor if its text is the same.
                let same = this.editor.as_ref().map(|(shown, _)| shown).filter(|shown| {
                    let is_shown = this.shown.as_ref().and_then(Previewed::path) == this.previewed.path();
                    is_shown && document.as_ref().is_some_and(|document| shown.same_text(document))
                });
                this.document = same.cloned().or(document);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows a file's problems in its editor.
    pub fn set_problems(&mut self, problems: std::rc::Rc<Vec<jolt_editor::Diagnostic>>, cx: &mut Context<Self>) {
        self.problems = problems;
        if let Some((_, editor)) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_diagnostics(self.problems.to_vec(), cx));
        }
    }

    /// Shows what `replacement` makes of a single usage, or nothing.
    pub fn set_replacement(&mut self, replacement: Option<Replacement>, cx: &mut Context<Self>) {
        if self.replacement != replacement {
            self.replacement = replacement;
            cx.notify();
        }
    }

    /// Stops following the usages; what shows stays until others do.
    pub fn stop(&mut self) {
        (self.job, self.document) = (None, None);
    }

    /// The usages given next show as others would, centered, even if they are the same.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|(_, editor)| editor.focus_handle(cx).is_focused(window))
    }

    fn outdated(&self) -> bool {
        let Some(document) = self.document.as_ref().filter(|_| self.previewed.path().is_some()) else { return false };
        !self.editor.as_ref().is_some_and(|(shown, _)| Arc::ptr_eq(shown, document))
            || self.shown.as_ref() != Some(&self.previewed)
            || self.shown_replacement != self.wanted_replacement()
    }

    fn wanted_replacement(&self) -> Option<(Previewed, Replacement)> {
        Some((self.previewed.clone(), self.replacement.clone()?))
    }

    /// `highlight`'s balloon: what the one selected usage would be replaced by.
    fn show_replacement(&mut self, document: &Document, editor: &Entity<Editor>, usages: &[(usize, usize)], cx: &mut Context<Self>) {
        self.shown_replacement = self.wanted_replacement();
        let preview = self.replacement.as_ref().and_then(|replacement| {
            let &[(start, end)] = usages else { return None };
            let text = replacement.search.replacer(document).replacement(start, end, &replacement.text).ok()??;
            // `showBalloon`: above near the document's end.
            let above = document.position_of(end).0 + 3 > document.line_count();
            let position = if above { jolt_ui::balloon::Position::Above } else { jolt_ui::balloon::Position::Below };
            Some(jolt_editor::replacement::ReplacementPreview { start, end, text, position, pane_inset: 1. })
        });
        editor.update(cx, |editor, cx| editor.set_replacement_preview(preview, cx));
    }

    /// `resetEditor`: an editor on the usages' document, made again when the document changes
    /// (`createEditor`), the usages highlighted and the first centered (`highlight`); and its VCS
    /// change markers, as every editor of a tracked file has.
    fn update_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(document), Some(path)) = (self.document.clone(), self.previewed.path().cloned()) else { return };
        let editor = match &self.editor {
            Some((shown, editor)) if Arc::ptr_eq(shown, &document) => editor.clone(),
            _ => {
                let editor = cx.new(|cx| {
                    let mut editor = Editor::new(document.clone(), window, cx);
                    editor.set_kind(jolt_editor::EditorKind::Preview, cx);
                    match self.kind {
                        PreviewKind::Editor => {}
                        PreviewKind::Renderer => editor.set_renderer_mode(cx),
                        PreviewKind::Viewer => {
                            editor.set_viewer(true, cx);
                            editor.hide_line_markers(cx);
                        }
                        PreviewKind::Descriptor => editor.set_viewer(true, cx),
                    }
                    let handler = self.area.upgrade().map(|area| ReadonlyStatusHandler::of(&area, cx));
                    let access = handler.map(|handler| std::rc::Rc::new(FileAccess { handler, path: path.to_path_buf() }) as _);
                    editor.set_write_access(access);
                    // The file's undo history with its document (`UndoManager` keeps it by file).
                    if let Some(source) = self.area.upgrade().and_then(|area| area.read(cx).cached_editor(&path)) {
                        editor.sync_document(&source, cx);
                    }
                    editor
                });
                // Made with `isEditor`: its editor edits the file's document.
                let file = path.clone();
                cx.subscribe(&editor, move |this, editor, event: &jolt_editor::EditorEvent, cx| {
                    if let jolt_editor::EditorEvent::BookmarkClicked { line, click } = event {
                        let clicked = this.area.update(cx, |area, cx| area.bookmark_clicked(&editor, &file, *line, *click, cx));
                        return clicked.unwrap_or_default();
                    }
                    if let jolt_editor::EditorEvent::UndoCommand { id, redo } = event {
                        let (area, editor, id, redo) = (this.area.clone(), editor.clone(), *id, *redo);
                        cx.defer(move |cx| {
                            let Some(area) = area.upgrade() else { return };
                            cx.with_window(area.entity_id(), |window, cx| {
                                area.update(cx, |area, cx| area.undo_command(id, redo, Some(&editor), window, cx))
                            });
                        });
                    }
                    let jolt_editor::EditorEvent::DocumentChanged(change) = event else { return };
                    let Some((before, _)) = this.editor.clone().filter(|(_, shown)| *shown == editor) else { return };
                    let (area, file, change) = (this.area.clone(), file.clone(), change.clone());
                    cx.defer(move |cx| {
                        let Some(area) = area.upgrade() else { return };
                        cx.with_window(area.entity_id(), |window, cx| {
                            area.update(cx, |area, cx| area.preview_edited(&file, before, &editor, change, window, cx));
                        });
                    });
                })
                .detach();
                editor.update(cx, |editor, cx| editor.set_diagnostics(self.problems.to_vec(), cx));
                self.editor = Some((document.clone(), editor.clone()));
                self.shown = None;
                self.markers = Some(Self::mark(&editor, &path, &document, cx));
                self.show_bookmarks(&editor, &path, cx);
                editor
            }
        };
        let length = document.len_chars();
        let usages: Vec<_> = self.previewed.usages().iter().map(|&(start, end)| (start.min(length), end.min(length))).collect();
        self.show_replacement(&document, &editor, &usages, cx);
        if self.shown.as_ref() == Some(&self.previewed) {
            return;
        }
        Self::highlight(&editor, &usages, cx);
        // The first usage is highlighted last, so that the caret ends up there.
        let caret = match &self.previewed {
            // `OpenFileDescriptor.navigateIn`, which does nothing without a place.
            Previewed::Place(_, line) => line.map(|line| document.char_index(line.min(document.line_count() - 1), 0)),
            _ => usages.first().map(|&(_, end)| end),
        };
        if let Some(caret) = caret {
            editor.update(cx, |editor, cx| editor.move_caret_and_center(caret, cx));
        }
        self.shown = Some(self.previewed.clone());
    }

    /// The gutter shows the file's bookmarks, as every editor on its document does.
    fn show_bookmarks(&mut self, editor: &Entity<Editor>, path: &Arc<MachinePathBuf>, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else { return };
        let manager = area.read(cx).bookmarks().clone();
        let (path, editor) = (path.clone(), editor.downgrade());
        let show = move |manager: &Entity<crate::bookmarks::BookmarksManager>, cx: &mut App| {
            let shown = manager.read(cx).in_gutter(&path, cx);
            editor.update(cx, |editor, cx| editor.set_bookmarks(shown, cx)).ok();
        };
        show(&manager, cx);
        self.bookmarks = Some(cx.observe(&manager, move |_, manager, cx| show(&manager, cx)));
    }

    /// `EditorColors.SEARCH_RESULT_ATTRIBUTES` over the usages.
    fn highlight(editor: &Entity<Editor>, usages: &[(usize, usize)], cx: &mut Context<Self>) {
        let highlighters = usages
            .iter()
            .filter(|(start, end)| start < end)
            .map(|&(start, end)| jolt_editor::markup::RangeHighlighter::search_result(start, end, ADDITIONAL_SYNTAX_LAYER, cx));
        let highlighters = highlighters.collect();
        editor.update(cx, |editor, cx| editor.set_highlighters(highlighters, cx));
    }

    /// The editor's VCS change markers, against the text it shows.
    fn mark(editor: &Entity<Editor>, path: &Arc<MachinePathBuf>, document: &Arc<Document>, cx: &mut Context<Self>) -> Task<()> {
        let (path, document, target) = (path.clone(), document.clone(), editor.downgrade());
        let repository = crate::git::Repository::discover(&path, cx);
        cx.spawn(async move |_, cx| {
            let ranges =
                cx.background_spawn(
                    async move { crate::editor_area::Base::of(repository.as_ref(), &path).await.ranges(&document.contents()) },
                );
            let ranges = ranges.await;
            target.update(cx, |editor, cx| editor.set_line_status(ranges, cx)).ok();
        })
    }

    /// The document of `path` changed, here, in an editor or by a replacement: the preview shows
    /// it, the usages following the change (their range markers).
    pub fn document_changed(&mut self, path: &MachinePath, source: &Entity<Editor>, change: &DocumentChange, cx: &mut Context<Self>) {
        let (before, after) = (self.document.clone(), source.read(cx).document().clone());
        let follow = |previewed: &mut Previewed| {
            if previewed.path().is_none_or(|shown| shown.as_path() != path) {
                return false;
            }
            match previewed {
                Previewed::Usages(_, usages) => {
                    for (start, end) in usages {
                        // A usage whose text is gone has no place left.
                        let range = jolt_editor::apply_change(*start..*end, change).unwrap_or_default();
                        (*start, *end) = (range.start, range.end);
                    }
                }
                Previewed::Place(_, Some(line)) => {
                    let start = before.as_ref().map(|before| before.char_index((*line).min(before.line_count() - 1), 0));
                    if let Some(moved) = start.and_then(|start| jolt_editor::apply_change(start..start, change)) {
                        *line = after.position_of(moved.start).0;
                    }
                }
                _ => {}
            }
            true
        };
        follow(&mut self.previewed);
        let Some(shown) = self.shown.as_mut() else { return };
        if !follow(shown) {
            return;
        }
        let (Some(shown), Some((_, editor))) = (self.shown.clone(), self.editor.clone()) else { return };
        let Some(path) = shown.path().cloned() else { return };
        let (usages, document) = (shown.usages(), after);
        if !Arc::ptr_eq(editor.read(cx).document(), &document) {
            editor.update(cx, |editor, cx| editor.sync_document(source, cx));
        }
        self.document = Some(document.clone());
        self.editor = Some((document.clone(), editor.clone()));
        Self::highlight(&editor, usages, cx);
        self.show_replacement(&document, &editor, usages, cx);
        self.markers = Some(Self::mark(&editor, &path, &document, cx));
        cx.notify();
    }

    /// Whether the preview shows the file at `path`.
    pub fn shows(&self, path: &MachinePath) -> bool {
        self.shown.as_ref().and_then(Previewed::path).is_some_and(|shown| shown.as_path() == path)
    }
}

impl Render for UsagePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.outdated() {
            // Not while drawing: GPUI takes an entity read then as shown in this window, and the
            // file's editor and the editor area may belong to another.
            let panel = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                panel
                    .update(cx, |this, cx| {
                        this.update_editor(window, cx);
                        cx.notify();
                    })
                    .ok();
            });
        }
        let content = match &self.previewed {
            Previewed::Usages(..) | Previewed::Place(..) => self.editor.as_ref().map(|(_, editor)| editor.clone().into_any_element()),
            // The panel's empty text: UsageViewBundle `select.the.usage.to.preview`,
            // `usage.preview.isnt.available`, or `several.occurrences.selected`, its second line
            // secondary text.
            other => {
                let lines: &[&'static str] = match other {
                    Previewed::NotYet => &[jolt_ui::status_text::NOTHING_TO_SHOW],
                    Previewed::Several => &["Several files selected.", "Select occurrences from one file to preview."],
                    // ProblemsViewBundle `problems.view.preview.several.files`.
                    Previewed::SeveralProblems => &["Several files selected.", "Select problems from one file to preview."],
                    Previewed::Unavailable => &["There is no preview for the selected item"],
                    _ => &["Select item to preview"],
                };
                Some(
                    jolt_ui::size_aware::size_aware(move |size, window, cx| {
                        let lines = lines.iter().map(|line| jolt_ui::status_text::StatusLine::text(*line, cx)).collect();
                        jolt_ui::status_text::status_lines(lines, size.map(f32::from), true, window, cx)
                    })
                    .into_any_element(),
                )
            }
        };
        let theme = cx.theme();
        // The panel's background shows behind its text only: an editor has its own.
        let background = if self.kind != PreviewKind::Editor && self.previewed.path().is_none() {
            theme.color_or("Popup.background", 0x2B2D30)
        } else {
            jolt_ui::current_theme::editor::background(theme)
        };
        // The viewer's border (`UIUtil.LARGE_VGAP`).
        let left = if self.kind == PreviewKind::Viewer && self.previewed.path().is_some() { VIEWER_INSET } else { 0. };
        div().size_full().relative().bg(background).pl(gpui::px(left)).children(content)
    }
}
