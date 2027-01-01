// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/tabActions/CloseTab.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorEmptyTextPainter.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileEditorManagerImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt (EditorTabLabel)
// - platform/platform-api/src/com/intellij/ui/tabs/impl/SingleHeightTabs.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt (layoutComp, entry point position)
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (invokePopup)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/ContextMenuPopupHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/generation/actions/GenerateAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt
// - platform/scratch/backend/src/com/intellij/ide/scratch/ScratchFromSelectionIntention.java
// - platform/platform-impl/src/com/intellij/ide/actions/SearchWebAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/BackAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ForwardAction.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/history/IdeDocumentHistoryImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/PasteFromHistoryAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/CopyReferenceAction.java
// - platform/refactoring/src/com/intellij/ide/actions/FqnUtil.java

//! The editor area: editor tabs over the open file's editor.

mod analysis_ignore_banner;
mod bookmarks;
mod closed_tabs;
mod commands;
mod connection_banner;
pub(crate) use file_steps::{Done, FileStep, Kinds, back_in};
use jolt_protocol::{ListSearchedFiles, SearchedFiles};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_util::strings::system_independent;
pub(crate) use patching::Contents;
pub(crate) use patching::{ContentChange, FilePatch, Patched};
pub(crate) mod breadcrumbs;
mod context_actions;
pub(crate) mod disk;
mod documents;
mod dropped_files;
mod editor_config_banner;
pub(crate) mod encodings;
mod file_dialogs;
mod file_events;
mod file_steps;
mod files;
mod floating;
mod forced_wraps_banner;
mod groups;
pub(crate) mod image_viewer;
pub(crate) mod indents;
mod line_status;
mod loading;
mod logs;
mod opening;
mod partial_commits;
mod patching;
mod places;
pub(crate) mod revision_files;
mod saving;
mod scratches;
mod stage_changes;
mod staged_documents;
mod sticky_lines;
pub(crate) use line_status::{Base, FileChanges};
pub(crate) use partial_commits::PartialTexts;
mod storage;
pub(crate) mod tab_drag;
mod tab_order;
mod tab_strip;
mod workspace;
mod zoom_indicator;

pub(crate) use file_events::FileEvents;
use tab_strip::TabButton;

use futures::future::BoxFuture;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, TextAlign, TextRun, Window,
    canvas, div, point, prelude::FluentBuilder as _, px,
};
use jolt_editor::{ContextAction, Editor, EditorEvent, Opened};
use jolt_protocol::FileStamp;
use jolt_settings::{NextTab, TabOptions};
use jolt_ui::advanced_settings::{HIDE_SELECTION_TOOLBAR, Value};
use jolt_ui::current_theme::{editor, editor_tabs};
use jolt_ui::editor_notification_panel::EditorNotificationPanel;
use jolt_ui::hover::Hover;
use jolt_ui::icons::general;
use jolt_ui::jb_tabs::label::{ActionsPosition, LabelFade, LabelGeometry, LabelLayout, LabelParts, LabelRules, LabelState, fadeout};
use jolt_ui::jb_tabs::{layout as tab_layout, rows as tab_rows};
use jolt_ui::popup_menu::{ActionGroups, ContextMenu, MenuIcon, present};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, icon};

use crate::bookmarks::{Bookmark, BookmarkContext, BookmarkState};
use crate::context_menus::{FileContext, FileInfo};
use crate::file_statuses::FileStatuses;
use crate::find_files::{SearchSource, scope_of};
use crate::line_status_popup::ChunkCommitState;
use crate::problem_files::ProblemFiles;
use crate::project_files::{Folders, ProjectFiles};
use crate::project_view::file_icon_for;
use crate::workers;
use crate::workers::servers;

/// A comparison tab's icon (`DiffVirtualFile`'s file type, `AllIcons.Actions.Diff`).
const DIFF_ICON: &str = "expui/vcs/diff.svg";

enum TabContent {
    Editor(Entity<Editor>),
    Image(Entity<image_viewer::ImageViewer>),
    /// A file that is being read.
    Loading(loading::Loading),
    /// A file the editor cannot show, and why.
    Notice(SharedString),
    /// A comparison (`DiffVirtualFile`'s `DiffEditorViewerFileEditor`).
    Diff(DiffTab),
    /// The Git log (`VcsLogEditor`).
    Log(logs::EditorLog),
}

/// The changes a comparison tab moves between (`ChangeDiffRequestChain`) and the one asked for last.
struct RequestedDiff {
    chain: Vec<crate::change_diff::ChangeRequest>,
    index: usize,
    /// The load for it: a later one replaces those before.
    load: usize,
}

/// A comparison tab's viewer and its subscriptions (Go to Change, Jump to Source).
struct DiffTab {
    view: Entity<crate::clipboard_diff::ClipboardDiff>,
    source: DiffSource,
    /// Each side's file, which the navigation bar shows for the current side (the viewer's
    /// `VIRTUAL_FILE`).
    files: [Option<DiffFile>; 2],
    /// The file whose text in the index it shows, which is saved when the comparison goes.
    staged: Option<MachinePathBuf>,
    places: crate::diff_places::DiffPlaces,
    _subscriptions: Vec<gpui::Subscription>,
}

/// A comparison side's file: its path, icon, and whether the side is that file in the work tree
/// rather than a revision of it (a `LightVirtualFile`, outside the project).
#[derive(Clone)]
pub(crate) struct DiffFile {
    pub path: MachinePathBuf,
    pub icon: &'static str,
    pub local: bool,
}

impl DiffFile {
    fn new(path: &MachinePath, local: bool) -> Self {
        Self { path: path.to_path_buf(), icon: file_icon_for(path), local }
    }
}

/// Where a comparison tab comes from. A changes tree's diff preview has one tab, which follows the
/// tree (`EditorTabDiffPreview.previewFile`); Show Diff opens a tab of its own each time
/// (`ChainDiffVirtualFile`), as do the other comparisons.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum DiffSource {
    /// The Commit view's changes or staging area (`ChangesViewEditorDiffPreview`,
    /// `GitStageEditorDiffPreview`).
    Commit,
    /// The changes of a tab of the Git log (`VcsLogEditorDiffPreview`), each having a preview of its own.
    Log(gpui::EntityId),
    /// The Changes tool window's changes (`ChangesBrowserToolWindowTreeEditorDiffPreview`).
    Changes,
    /// The changes of a file in its history (`FileHistoryEditorDiffPreview`), each history having a preview of its own, with
    /// the name of the history's file.
    History(gpui::EntityId, SharedString),
    /// `ShowDiffAction`'s chain.
    Chain,
}

impl DiffSource {
    /// The preview's tab, kept as the preview changes; none for a chain, which gets a new tab.
    fn preview(&self) -> Option<&'static str> {
        match self {
            Self::Commit => Some("Commit"),
            Self::Log(_) => Some("Repository Diff"),
            // VcsBundle `changes.editor.diff.preview.title`.
            Self::Changes => Some("Changes"),
            // VcsLogBundle `file.history.diff.preview.editor.tab.name`.
            Self::History(..) => Some("History"),
            Self::Chain => None,
        }
    }

    /// The path of the preview's tab.
    fn preview_key(&self) -> Option<MachinePathBuf> {
        match self {
            Self::History(view, _) | Self::Log(view) => Some(diff_key(&format!("{} {}", self.preview()?, view.as_u64()))),
            _ => self.preview().map(diff_key),
        }
    }

    /// The tab's name (`getEditorTabName`): a preview's is VcsBundle
    /// `commit.editor.diff.preview.title` or VcsLogBundle `vcs.log.diff.preview.editor.tab.name`
    /// with the change's file name (`Wrapper.getPresentableName`), a history's with its file's; a chain's is its request's title
    /// (`ChainDiffVirtualFile`).
    fn title(&self, request: &crate::change_diff::ChangeRequest) -> String {
        match (self, self.preview()) {
            (Self::History(_, name), Some(prefix)) => format!("{prefix}: {name}"),
            (_, Some(prefix)) => format!("{prefix}: {}", request.file_name()),
            (_, None) => request.title(),
        }
    }

    /// Whether the preview gets other files (`isNavigationEnabled`), which a file's history doesn't.
    fn has_other_files(&self) -> bool {
        matches!(self, Self::Commit | Self::Log(_) | Self::Changes)
    }
}

/// The path a comparison tab has among the tabs (its `DiffVirtualFile`): no file has it.
fn diff_key(name: &str) -> MachinePathBuf {
    MachinePathBuf::from(format!("diff:{name}"))
}

fn is_diff_key(path: &MachinePath) -> bool {
    path.to_str().is_some_and(|path| path.starts_with("diff:"))
}

/// Whether a tab's path is the key of a comparison or a log, not a file's.
fn is_key_of_other(path: &MachinePath) -> bool {
    is_diff_key(path) || path.to_str().is_some_and(|path| path.starts_with("log:"))
}

struct EditorTab {
    side: usize,
    /// The groups it is pinned in, and its place in each (`tab_order`).
    pins: std::collections::BTreeSet<usize>,
    places: std::collections::BTreeMap<usize, usize>,
    mirrors: std::collections::BTreeMap<usize, TabContent>,
    svg_layout: image_viewer::Layout,
    file: Option<storage::FileState>,
    preview: bool,
    path: MachinePathBuf,
    name: SharedString,
    /// The file type's icon (`FileTypeManager`'s type, detected once from the content when the
    /// extension doesn't tell it).
    icon: &'static str,
    content: TabContent,
    stamp: Option<FileStamp>,
    /// A document made for a comparison, without a tab.
    compared: bool,
    /// The file's revision it shows, if it isn't the file on the disk.
    revision: Option<std::rc::Rc<revision_files::RevisionFile>>,
    /// Which labels it covers: those with a lower number.
    order: i64,
}

impl EditorTab {
    /// The text editor that shows it in the group `side`.
    fn editor_in(&self, side: usize) -> Option<&Entity<Editor>> {
        match self.mirrors.get(&side).filter(|_| self.side != side).unwrap_or(&self.content) {
            TabContent::Editor(editor) => Some(editor),
            _ => None,
        }
    }

    fn is_diff(&self) -> bool {
        matches!(self.content, TabContent::Diff(_))
    }

    /// Whether it shows a file, on the disk or a revision, rather than a comparison or the log.
    fn has_file(&self) -> bool {
        // A comparison that can't be loaded has a notice.
        !matches!(self.content, TabContent::Diff(_) | TabContent::Log(_)) && !is_diff_key(&self.path)
    }

    fn diff(&self) -> Option<&Entity<crate::clipboard_diff::ClipboardDiff>> {
        match &self.content {
            TabContent::Diff(diff) => Some(&diff.view),
            _ => None,
        }
    }

    fn new(path: MachinePathBuf, side: usize, preview: bool, content: TabContent) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self {
            side,
            pins: Default::default(),
            places: Default::default(),
            mirrors: Default::default(),
            svg_layout: image_viewer::Layout::initial(&path),
            file: None,
            icon: file_icon_for(&path),
            name: name.into(),
            order: tab_drag::added_order(),
            content,
            stamp: None,
            compared: false,
            revision: None,
            preview,
            path,
        }
    }

    /// Only load a document for a new tab. Explicitly opening a preview must
    /// keep its editor, caret and undo stack.
    fn open(
        tabs: &mut Vec<Self>,
        side: usize,
        active: Option<usize>,
        path: MachinePathBuf,
        preview: bool,
        load: impl FnOnce(&MachinePath) -> TabContent,
    ) -> usize {
        match tabs.iter().position(|tab| tab.path == path) {
            Some(index) => {
                // EditorWindow.shouldReservePreview never demotes a regular tab.
                tabs[index].preview &= preview;
                index
            }
            None => {
                let content = load(&path);
                // EditorWindow inserts a preview at the old preview's position,
                // then trimToSize retires the previous preview on any new open.
                let previous = tabs.iter().position(|tab| tab.preview && tab.side == side);
                let mut index = active.map_or(tabs.len(), |active| active + 1);
                if let Some(old) = previous {
                    tabs.remove(old);
                    if preview {
                        index = old;
                    } else if old < index {
                        index -= 1;
                    }
                }
                tabs.insert(index, EditorTab::new(path, side, preview, content));
                index
            }
        }
    }
}

#[derive(Clone, Copy)]
enum OpenMode {
    Focus,
    Select,
    Preview,
}

/// Shared between projects in the client, independent of worker connections.
pub(crate) struct ClientPlugins(pub jolt_plugins::client::Runtime);
impl gpui::Global for ClientPlugins {}
impl Default for ClientPlugins {
    fn default() -> Self {
        Self(jolt_plugins::client::Runtime::new(Default::default()))
    }
}

pub struct EditorArea {
    pub(crate) plugins: jolt_plugins::client::SharedSession,
    partial_changes: Entity<crate::partial_changes::PartialChanges>,
    /// The open files that can't be written, for their editors.
    protected: std::rc::Rc<std::cell::RefCell<std::collections::HashSet<MachinePathBuf>>>,
    /// Whether the files of the project's server can't be changed, as there is no connection to it.
    cut_off: std::rc::Rc<std::cell::Cell<bool>>,
    /// The commits of the project, for tabs of the log.
    log: Option<Entity<crate::log_data::LogData>>,
    bookmarks: Entity<crate::bookmarks::BookmarksManager>,
    groups: groups::Groups,
    history: workspace::History,
    /// The active tab's editor, as the editors know it.
    selected_editor: Option<gpui::WeakEntity<Editor>>,
    prompting: bool,
    /// The files whose conflict between their document and their changed file waits for its
    /// dialog (`MemoryDiskConflictResolver`'s conflict queue), in the order they came; a save of
    /// one of them, or of the one whose dialog shows, is vetoed.
    /// How many texts were sent to be saved.
    saves: u64,
    conflicts: Vec<files::Stored>,
    loading: loading::AfterLoading,
    /// The files to be read again in another encoding.
    reloading: std::collections::HashMap<MachinePathBuf, encodings::Reloading>,
    recovery_dir: Option<std::path::PathBuf>,
    root: MachinePathBuf,
    tabs: Vec<EditorTab>,
    /// The documents of files changed without a tab (`documents`).
    documents: Vec<EditorTab>,
    revisions: revision_files::RevisionFiles,
    staged_documents: Vec<staged_documents::StagedDocument>,
    active: Option<usize>,
    focus_handle: FocusHandle,
    line_status: line_status::LineStatusBases,
    /// The comparison tabs opened, which names the next one's tab.
    diffs_opened: usize,
    /// The change each comparison tab was last asked to show while its texts load: a later
    /// request replaces an earlier one.
    diffs_requested: std::collections::HashMap<MachinePathBuf, RequestedDiff>,
    diff_loads: usize,
    /// The change markers' commit field: its message, kept between popups, and each file's
    /// amend state and width (`CommitChunkService`'s components, one per tracker).
    pub(crate) chunk_commit: ChunkCommitState,
    /// The open change marker popup, a hint in the window (`LineStatusMarkerPopupService`'s
    /// `LightweightHint`, forced lightweight).
    pub(crate) line_status_popup: Option<crate::line_status_popup::PopupHost>,
    zoom_indicator: zoom_indicator::ZoomIndicator,
    pub(crate) context_menu: ContextMenu,
    /// Show Context Actions was chosen in the editor's popup menu (`AnActionEvent.isFromContextMenu`).
    shows_actions_from_menu: bool,
    command_preview: context_actions::PreviewedCommand,
    /// Where each tab (its index and side) was painted, cut to the visible part.
    tab_bounds: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<(usize, usize), gpui::Bounds<Pixels>>>>,
    /// Find in Files, and its window.
    find_files: Option<(Entity<crate::find_files::FindFiles>, gpui::AnyWindowHandle)>,
    /// `FindManager.getFindInProjectModel`.
    find_model: crate::find_files::FindModel,
    commands: commands::Commands,
    /// The files of the closed tabs, the last closed last (`EditorHistoryManager`'s closed files).
    closed: Vec<closed_tabs::ClosedTab>,
    places: crate::place_history::PlaceHistory,
    /// The change whose popup shows once the view has stopped.
    change_after_scroll: Option<gpui::Task<()>>,
    /// Whether the Project tool window shows, which drops its line from the empty text.
    project_view_visible: bool,
    files: Entity<ProjectFiles>,
    /// What is known of the project's folders.
    folders: Folders,
    breadcrumbs: breadcrumbs::Panels,
}

/// Why all files are saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveReason {
    /// By an action, or before one that needs the files.
    Asked,
    /// Another application is used now.
    Deactivated,
    Idle,
}

/// What the editor area asks of the window it is in.
pub enum EditorAreaEvent {
    /// A file's text changed, in the editor given.
    DocumentChanged(MachinePathBuf, Entity<Editor>, jolt_editor::DocumentChange),
    /// A search to show in the Find tool window: Find in Files' "Open in Find Window", or the usages
    /// of a name.
    ShowUsages(crate::usage_view::UsageSearch),
    /// Ask for the options of a search for usages, then run it (`ShowSettingsAndFindUsages`).
    ShowUsagesOptions(crate::usage_view::LanguageUsages),
    /// A double click on a tab hides the tool windows, or shows those that it hid. If it does the like with the other groups too,
    /// whether that one's had all the room.
    HideToolWindows(Option<bool>),
    /// A click on a file's inspection widget: its problems in the Problems tool window.
    ToggleProblems(MachinePathBuf),
    /// The caret of a file went to a problem.
    WentToProblem(MachinePathBuf, jolt_editor::Diagnostic),
    /// A document has unsaved changes now, or none any more.
    UnsavedChanged,
    /// A file was saved.
    Saved(MachinePathBuf),
    /// All unsaved files were saved, these.
    SavedAll(Vec<MachinePathBuf>),
    /// Search Everywhere's files with a name.
    FindFile(String),
    /// `RevealFileInReworkedTerminalAction` on a file.
    OpenInTerminal(MachinePathBuf),
    /// A link to a folder was followed.
    SelectInProject(MachinePathBuf),
    /// Files were made, renamed or deleted.
    FilesChanged(FileEvents),
    /// A file's document took the text the file has now.
    Refreshed(MachinePathBuf),
    /// A file's document was replaced by another.
    Reloaded(MachinePathBuf),
    /// An operation here changed the repository (a commit from a change marker's popup): the Git
    /// views read it again.
    VcsChanged,
    /// A tab was right-clicked (`EditorTabbedContainer`'s popup, `EditorTabPopupMenu`).
    TabContextMenu { index: usize, position: gpui::Point<Pixels> },
    /// A diff preview went on to another change, which its tree is to select.
    PreviewShows(DiffSource, crate::change_diff::ChangeRequest),
    /// Escape closed a diff preview, whose tree takes the focus back.
    PreviewClosed(DiffSource),
    /// A tab of the log was opened, whose requests are to be heard.
    LogOpened(Entity<crate::log_view::GitLogView>),
    /// A file action was chosen in an editor's popup menu, for its file.
    FileAction { id: gpui::SharedString, path: MachinePathBuf, info: FileInfo },
}

impl gpui::EventEmitter<EditorAreaEvent> for EditorArea {}

impl Focusable for EditorArea {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EditorArea {
    /// Opens the settings at a page, for this project.
    pub(crate) fn open_settings(&self, page: &'static str, cx: &mut App) {
        let name = self.root.file_name().unwrap_or_default().to_string_lossy().into_owned();
        jolt_settings::open_at(Some((name.into(), self.root.clone())), page, cx);
    }

    pub fn new(root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        // Tabs take their files' status colors as version control refreshes, and the editors
        // their markers against the new base.
        cx.observe_global::<FileStatuses>(|this: &mut Self, cx| {
            this.reload_line_status_bases(cx);
            this.update_shown_formats(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<servers::Servers>(|this: &mut Self, cx| {
            let cut_off = !servers::takes_changes(&this.root.machine(), cx);
            this.cut_off.set(cut_off);
            cx.notify();
        })
        .detach();
        cx.on_release(|this, cx| file_steps::forget(&this.root, this.commands.on_worker(), cx)).detach();
        analysis_ignore_banner::init(cx);
        forced_wraps_banner::init(cx);
        cx.observe_global::<forced_wraps_banner::Disabled>(|_, cx| cx.notify()).detach();
        cx.observe_global::<analysis_ignore_banner::Dismissed>(|_, cx| cx.notify()).detach();
        // `PsiAwareFileEditorManagerImpl.MyProblemListener`.
        cx.observe_global::<ProblemFiles>(|_, cx| cx.notify()).detach();
        // `ProjectEditorTree.MyUISettingsListener`: a lower tab limit applies at once.
        cx.observe_global::<TabOptions>(|this: &mut Self, cx| {
            for side in this.sides() {
                this.trim_group(side, opening::BeforeOpening::Selected(None), cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_global::<jolt_editor::code_style::CodeStylesChanged>(|_, cx| cx.notify()).detach();
        let older = workspace::older_bookmarks(&root);
        let bookmarks = cx.new(|cx| crate::bookmarks::BookmarksManager::new(root.clone(), older, cx));
        Self::observe_bookmarks(&bookmarks, cx);
        let files = ProjectFiles::of(&root, cx);
        cx.observe(&files, |this, _, cx| this.take_folders(cx)).detach();
        cx.observe_self(|this, cx| {
            this.note_protected();
            this.look_up_tabs(cx);
        })
        .detach();
        Self {
            plugins: std::rc::Rc::new(std::cell::RefCell::new(cx.default_global::<ClientPlugins>().0.session())),
            partial_changes: cx.new(|_| Default::default()),
            protected: Default::default(),
            cut_off: std::rc::Rc::new(std::cell::Cell::new(!servers::takes_changes(&root.machine(), cx))),
            log: None,
            bookmarks,
            groups: Default::default(),
            history: Default::default(),
            selected_editor: None,
            prompting: false,
            saves: 0,
            conflicts: Vec::new(),
            loading: Default::default(),
            reloading: Default::default(),
            recovery_dir: files::recovery_dir(&root),
            chunk_commit: ChunkCommitState::new(root.clone()),
            root,
            tabs: Vec::new(),
            documents: Vec::new(),
            revisions: Default::default(),
            staged_documents: Vec::new(),
            active: None,
            focus_handle: cx.focus_handle(),
            line_status: Default::default(),
            diffs_opened: 0,
            diffs_requested: Default::default(),
            diff_loads: 0,
            line_status_popup: None,
            zoom_indicator: Default::default(),
            context_menu: ContextMenu::default(),
            shows_actions_from_menu: false,
            command_preview: Default::default(),
            tab_bounds: Default::default(),
            find_files: None,
            find_model: crate::find_files::FindModel::new(cx),
            commands: Default::default(),
            closed: Vec::new(),
            places: Default::default(),
            change_after_scroll: None,
            project_view_visible: true,
            files,
            folders: Default::default(),
            breadcrumbs: Default::default(),
        }
    }

    /// What is excluded shows in the tabs' colors.
    fn take_folders(&mut self, cx: &mut Context<Self>) {
        let colored = |this: &Self| this.tabs.iter().map(|tab| this.is_non_project(tab)).collect::<Vec<_>>();
        let before = colored(self);
        self.folders = self.files.read(cx).folders().clone();
        if colored(self) != before {
            cx.notify();
        }
    }

    /// Has the folders of the files in the tabs told.
    fn look_up_tabs(&mut self, cx: &mut Context<Self>) {
        let folder = |tab: &EditorTab| {
            let path = tab.is_file().then(|| self.root.join(&tab.path))?;
            let folder = path.parent().filter(|folder| folder.starts_with(&self.root))?;
            self.folders.get(folder).is_none().then(|| folder.to_owned())
        };
        let new: Vec<_> = self.tabs.iter().filter_map(folder).collect();
        if !new.is_empty() {
            self.files.update(cx, |files, cx| files.load(new, cx));
        }
    }

    /// Whether the project excludes the file.
    pub(crate) fn is_excluded(&self, path: &MachinePath) -> bool {
        self.folders.is_excluded(path)
    }

    /// `NonProjectFilesScope`: an excluded file or one outside the project, but no scratch file
    /// and nothing that isn't a file (`EditorTabColorProviderImpl` gives its tab the scope's color).
    fn is_non_project(&self, tab: &EditorTab) -> bool {
        tab.is_file() && self.is_path_non_project(&self.root.join(&tab.path))
    }

    pub(crate) fn project_files(&self) -> &Entity<ProjectFiles> {
        &self.files
    }

    pub(crate) fn folders(&self) -> &Folders {
        &self.folders
    }

    pub(crate) fn is_path_non_project(&self, path: &MachinePath) -> bool {
        if path.starts_with(&self.root) {
            self.folders.is_excluded(path)
        } else if crate::scratches::is_place(&self.root) {
            // That window is for them.
            false
        } else {
            !crate::project_view::scratch_dir().is_some_and(|scratches| path.starts_with(scratches))
        }
    }

    /// Shows the change at `index` of `chain` in a comparison tab: its preview's for a changes
    /// tree, or a new one for Show Diff (`ShowDiffAction` with `ChangeDiffRequestChain`). Its
    /// toolbar moves to the other changes. The local side follows the file's open editor, if it
    /// has one.
    pub(crate) fn show_change_diff(
        &mut self,
        chain: Vec<crate::change_diff::ChangeRequest>,
        index: usize,
        source: DiffSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_change_diff_at(chain, index, source, None, window, cx);
    }

    /// [`Self::show_change_diff`], a new comparison starting at `start`.
    pub(crate) fn show_change_diff_at(
        &mut self,
        chain: Vec<crate::change_diff::ChangeRequest>,
        index: usize,
        source: DiffSource,
        start: Option<crate::diff_viewer::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.diff_key(&source);
        match self.keep_comparison(&key, &chain, index, cx) {
            Some(tab) => self.activate(tab, window, cx),
            None => self.load_change_diff(key, source, chain, index, start, true, window, cx),
        }
    }

    /// The comparison in the tab `key` stays as it is, if it is of the change asked for (`DiffRequestProcessor.applyRequest` with
    /// the request that is shown). The tab's index.
    fn keep_comparison(
        &mut self,
        key: &MachinePath,
        chain: &[crate::change_diff::ChangeRequest],
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let tab = self.tabs.iter().position(|tab| tab.path == key)?;
        let (TabContent::Diff(diff), Some(requested)) = (&self.tabs[tab].content, self.diffs_requested.get_mut(key)) else { return None };
        let request = chain.get(index)?;
        if !requested.chain.get(requested.index)?.shows_the_same(request) || !diff.places.shows(request) {
            return None;
        }
        let counter = crate::change_diff::counter(chain, index);
        diff.view.update(cx, |view, cx| {
            view.set_place((index, chain.len()), counter, request.change_list(), cx);
            view.track(request, &self.partial_changes, cx);
        });
        (requested.chain, requested.index) = (chain.to_vec(), index);
        Some(tab)
    }

    /// A changes tree's diff preview follows the tree (`ChangeViewDiffRequestProcessor.refresh`): while its tab is open, it
    /// shows the change selected, or stays at the one it shows if that is one of several.
    pub(crate) fn update_preview(
        &mut self,
        event: &crate::commit_view::PreviewChange,
        source: DiffSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = source.preview_key() else { return };
        let Some(tab) = self.tabs.iter().find(|tab| tab.path == key) else { return };
        let (TabContent::Diff(diff), Some(requested)) = (&tab.content, self.diffs_requested.get(&key)) else { return };
        let chain = &event.chain;
        let Some(shown) = requested.chain.get(requested.index).cloned() else { return };
        let place = chain.iter().position(|request| request.is_of_same_file(&shown));
        let index = event.next_shown(Some(&shown));
        // `forceKeepCurrentFileWhileFocused`: a file that was edited here until it had no more changes stays.
        let keeps = event.from_refresh && source == DiffSource::Commit && place != Some(index);
        if keeps && window.is_window_active() && diff.view.read(cx).viewer().read(cx).has_focus(window, cx) {
            if event.has_one_selected && place.is_some() {
                cx.emit(EditorAreaEvent::PreviewShows(source, shown));
            }
            return;
        }
        let Some(request) = chain.get(index) else { return };
        let is_loading = request.included == shown.included && request.shows_the_same(&shown) && !diff.places.shows(request);
        if is_loading {
            if let Some(requested) = self.diffs_requested.get_mut(&key) {
                (requested.chain, requested.index) = (chain.clone(), index);
            }
        } else if self.keep_comparison(&key, chain, index, cx).is_none() {
            self.load_change_diff(key, source, chain.clone(), index, None, false, window, cx);
        }
    }

    /// `EditorTabDiffPreview.dispose`: with the tree that it follows a preview's tab goes too.
    pub(crate) fn close_preview(&mut self, source: &DiffSource, cx: &mut Context<Self>) {
        let index = source.preview_key().and_then(|key| self.tabs.iter().position(|tab| tab.path == key));
        if let Some(index) = index {
            self.close(index, cx);
            cx.notify();
        }
    }

    /// A new comparison tab's path, or its preview's.
    fn diff_key(&mut self, source: &DiffSource) -> MachinePathBuf {
        match source.preview_key() {
            Some(key) => key,
            None => {
                self.diffs_opened += 1;
                diff_key(&self.diffs_opened.to_string())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn load_change_diff(
        &mut self,
        key: MachinePathBuf,
        source: DiffSource,
        chain: Vec<crate::change_diff::ChangeRequest>,
        index: usize,
        start: Option<crate::diff_viewer::Start>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = chain.get(index).cloned() else { return };
        self.diff_loads += 1;
        let load = self.diff_loads;
        self.diffs_requested.insert(key.clone(), RequestedDiff { chain, index, load });
        let task = self.load_change(request.clone(), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let loaded = task.await;
            floating::update_here(&this, cx, |this, window, cx| match loaded {
                // A later request for the tab, or its closing, replaces this one.
                _ if this.diffs_requested.get(&key).is_none_or(|requested| requested.load != load)
                    || (!focus && !this.tabs.iter().any(|tab| tab.path == key)) => {}
                Ok(contents) => {
                    let RequestedDiff { chain, index, .. } = &this.diffs_requested[&key];
                    let (counter, chain) = (crate::change_diff::counter(chain, *index), (*index, chain.len()));
                    let titles = request.side_titles(source.preview().is_some());
                    let title = source.title(&request);
                    let in_chain = request.titles.is_none();
                    // `isNavigationEnabled`: a preview can get other files.
                    let chain = Some(chain).filter(|(_, count)| in_chain && (*count > 1 || source.has_other_files()));
                    let place = crate::clipboard_diff::ChainPlace::of(
                        &request,
                        chain,
                        Some(counter).filter(|_| in_chain && !matches!(source, DiffSource::History(..))),
                        cx,
                    );
                    let view = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::change(title, titles, contents, place, window, cx));
                    this.update_formats(&view, cx);
                    view.update(cx, |view, cx| view.track(&request, &this.partial_changes, cx));
                    // `DiffActionExecutor.getSelectedLine`: from the caret's line in the file's editor.
                    let local =
                        request.local_path().filter(|_| !in_chain && !request.is_with_local).and_then(|path| this.cached_editor(path));
                    let line = local.map(|editor| editor.read(cx).caret().line);
                    let start = start.or_else(|| Some(crate::diff_viewer::Start::Line(1, line?)));
                    let mut places = match this.tabs.iter_mut().find(|tab| tab.path == key).map(|tab| &mut tab.content) {
                        Some(TabContent::Diff(diff)) => {
                            diff.places.leave(&diff.view, cx);
                            std::mem::take(&mut diff.places)
                        }
                        _ => Default::default(),
                    };
                    let go_to = {
                        let (key, source) = (key.clone(), source.clone());
                        cx.subscribe_in(&view, window, move |this, _, event: &crate::clipboard_diff::GoToChange, window, cx| {
                            let Some(chain) = this.diffs_requested.get(&key).map(|requested| requested.chain.clone()) else { return };
                            let shown = chain.get(event.0).cloned();
                            this.load_change_diff(key.clone(), source.clone(), chain, event.0, event.1.clone(), true, window, cx);
                            if let Some(shown) = shown {
                                cx.emit(EditorAreaEvent::PreviewShows(source.clone(), shown));
                            }
                        })
                    };
                    let [jump, clipboard] = this.listen_to_comparison(&view, window, cx);
                    let files = [&request.before, &request.after].map(|side| {
                        side.as_ref().map(|(revision, path)| DiffFile::new(path, *revision == crate::change_diff::Revision::Local))
                    });
                    let staged = request.staged_path().map(MachinePath::to_path_buf);
                    places.enter(request, start, &view, cx);
                    let diff = DiffTab { view, source, files, staged, places, _subscriptions: vec![go_to, jump, clipboard] };
                    this.put_diff(key, diff, focus, window, cx);
                    this.release_compared(None, window, cx);
                }
                // `ErrorDiffRequest`.
                Err(error) => {
                    log::error!("Can't load revision content: {error}");
                    let notice = TabContent::Notice(crate::clipboard_diff::CANT_LOAD.into());
                    this.put_comparison(key, source.title(&request).into(), notice, focus, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows a comparison in the tab with path `key`, opening one after the current tab as a file
    /// opens (`DiffEditorTabFilesManager.showDiffFile`), and selects it, or only updates its
    /// content when `focus` is false.
    fn put_diff(&mut self, key: MachinePathBuf, mut diff: DiffTab, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The menus and the status bar show the state of its sides.
        let sides = diff.view.read(cx).viewer().read(cx).editors().clone();
        diff._subscriptions.extend(sides.map(|editor| cx.observe(&editor, |_, _, cx| cx.notify())));
        let name = diff.view.read(cx).title.clone();
        self.put_comparison(key, name, TabContent::Diff(diff), focus, window, cx);
    }

    /// Puts a comparison, or why there is none, in the tab with path `key`.
    fn put_comparison(
        &mut self,
        key: MachinePathBuf,
        name: SharedString,
        content: TabContent,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = match self.tabs.iter().position(|tab| tab.path == key) {
            Some(index) => {
                self.tabs[index].content = content;
                self.tabs[index].name = name;
                index
            }
            None => {
                let side = self.side();
                let place = self.place_after(self.active, side, cx);
                let index = self.add_tab(side, self.active, key, false, place, move |_| content);
                self.tabs[index].name = name;
                self.tabs[index].icon = DIFF_ICON;
                self.normalize_groups();
                index
            }
        };
        if focus {
            self.activate(index, window, cx);
        } else {
            cx.notify();
        }
    }

    /// Opens a comparison that isn't a change's in a new tab, `files` its sides' files.
    pub(crate) fn show_diff(
        &mut self,
        view: Entity<crate::clipboard_diff::ClipboardDiff>,
        files: [Option<&MachinePath>; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.diff_key(&DiffSource::Chain);
        let subscriptions = self.listen_to_comparison(&view, window, cx).into();
        let files = files.map(|path| path.map(|path| DiffFile::new(path, true)));
        self.put_diff(
            key,
            DiffTab { view, source: DiffSource::Chain, files, staged: None, places: Default::default(), _subscriptions: subscriptions },
            true,
            window,
            cx,
        );
    }

    /// Opens the file the comparison's Jump to Source names (`OpenInEditorAction`), and its sides' comparisons with the
    /// clipboard.
    fn listen_to_comparison(
        &mut self,
        view: &Entity<crate::clipboard_diff::ClipboardDiff>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [gpui::Subscription; 2] {
        use crate::clipboard_diff::{CompareWithClipboard, JumpToSource};
        [
            cx.subscribe_in(view, window, |this, _, event: &JumpToSource, window, cx| {
                this.open_source(event.clone(), window, cx);
            }),
            cx.subscribe_in(view, window, |this, _, event: &CompareWithClipboard, window, cx| {
                this.compare_with_clipboard(event.0.clone(), window, cx);
            }),
        ]
    }

    /// `CompareClipboardWithSelectionAction`.
    pub(crate) fn compare_with_clipboard(&mut self, side: crate::clipboard_diff::SideText, window: &mut Window, cx: &mut Context<Self>) {
        let path = side.path.clone();
        let view = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::with_clipboard(side, window, cx));
        self.show_diff(view, [None, path.as_deref()], window, cx);
    }

    /// Opens a compared file at the caret's place (`DocumentContentBase.MyNavigatable`).
    pub(crate) fn open_source(&mut self, source: crate::clipboard_diff::JumpToSource, window: &mut Window, cx: &mut Context<Self>) {
        let crate::clipboard_diff::JumpToSource { path, place, text } = source;
        self.remember(cx);
        self.open(path, window, cx);
        if let Some(TabContent::Editor(editor)) = self.active.map(|i| &self.tabs[i].content) {
            editor.update(cx, |editor, cx| {
                let document = editor.document();
                let line =
                    text.map_or(place.line, |text| jolt_editor::line_status::approximate_line(&text, &document.contents(), place.line));
                // `LineCol.toOffset`.
                let offset = match line < document.line_count() {
                    true => document.char_index(line, place.column.min(document.line_len(line))),
                    false => document.len_chars(),
                };
                editor.select_range(offset, offset, cx);
            });
        }
    }

    /// What shows the selected tab's comparison.
    pub(crate) fn shown_comparison(&self, cx: &App) -> Option<Entity<crate::diff_viewer::SimpleDiffViewer>> {
        match &self.tabs.get(self.active_diff()?)?.content {
            TabContent::Diff(diff) => Some(diff.view.read(cx).viewer().clone()),
            _ => None,
        }
    }

    /// The selected tab's comparison, in the main window.
    fn active_diff(&self) -> Option<usize> {
        self.active.filter(|&index| self.tabs.get(index).is_some_and(EditorTab::is_diff))
    }

    /// Escape in a comparison (`DiffEditorEscapeAction`, a preview's `handleEscapeKey`) closes
    /// its tab; a preview gives the focus back to its tree.
    fn close_diff(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let source = match self.tabs.get(index).map(|tab| &tab.content) {
            Some(TabContent::Diff(diff)) => diff.source.clone(),
            _ => DiffSource::Chain,
        };
        self.close(index, cx);
        if source.preview().is_some() {
            cx.emit(EditorAreaEvent::PreviewClosed(source));
            cx.notify();
        } else {
            self.focus_active(window, cx);
        }
    }

    pub(crate) fn compare(&mut self, left: MachinePathBuf, right: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let kinds = Kinds::read(&self.root, vec![left.clone(), right.clone()], cx);
        workers::detach(workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            if !kinds.is_same_file(&left, &right) {
                this.compare_others(left, right, window, cx);
            }
        }));
    }

    fn compare_others(&mut self, left: MachinePathBuf, right: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open(left.clone(), window, cx);
        let Some(TabContent::Editor(a)) = self.active.map(|i| &self.tabs[i].content) else { return };
        let a = a.clone();
        self.open(right.clone(), window, cx);
        let Some(TabContent::Editor(b)) = self.active.map(|i| &self.tabs[i].content) else { return };
        let view = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::files(&right, b, &left, &a, window, cx));
        self.update_formats(&view, cx);
        self.show_diff(view, [Some(&left), Some(&right)], window, cx);
    }
    pub fn open(&mut self, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.place(cx).is_some_and(|place| place.path != path) {
            self.remember(cx);
        }
        self.open_at_path(path, OpenMode::Focus, window, cx);
    }

    /// EditorTabActivation.SELECT leaves focus in the Project tree.
    pub(crate) fn select_from_tree(&mut self, path: MachinePathBuf, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at_path(path, if preview { OpenMode::Preview } else { OpenMode::Select }, window, cx)
    }

    /// What completes paths of files knows of the project.
    fn set_project_files(editor: &Entity<Editor>, cx: &mut Context<Self>) {
        // The area may be the one that makes the editor right now.
        let (area, editor) = (cx.weak_entity(), editor.downgrade());
        cx.defer(move |cx| {
            let Some((root, editor)) = area.read_with(cx, |area, _| area.root.clone()).ok().zip(editor.upgrade()) else { return };
            let (listed, recent) = (root.clone(), area.clone());
            let finding = workers::of_project(&root, cx);
            let (measuring, listing) = (finding.clone(), finding.clone());
            let files = jolt_editor::ProjectFiles {
                root,
                list: std::sync::Arc::new(move || {
                    let (worker, root) = (listing.clone(), listed.clone());
                    let scope = scope_of(&root, &root, SearchedFiles::Project);
                    Box::pin(async move {
                        let files = worker.ask(ListSearchedFiles { scope }).await.unwrap_or_default().into_iter();
                        let files = files.map(|path| worker.machine().path(&path));
                        files.filter_map(|path| Some(system_independent(path.strip_prefix(&root).ok()?))).collect()
                    })
                }),
                find: std::sync::Arc::new(move |asked| crate::files::referenced(&finding, asked)),
                measure: std::sync::Arc::new(move |paths| crate::files::picture_sizes(&measuring, paths)),
                open: std::rc::Rc::new(move |cx| area.read_with(cx, |area, cx| area.open_text_files(cx)).unwrap_or_default()),
                recent: std::rc::Rc::new(move |cx| {
                    let files = |area: &Self| {
                        let files = area.history.files().filter(|path| path.starts_with(&area.root));
                        files.take(jolt_editor::MAX_RECENT_FILES).cloned().collect()
                    };
                    crate::files::existing(recent.read_with(cx, |area, _| files(area)).unwrap_or_default(), cx)
                }),
            };
            editor.update(cx, |editor, _| editor.set_project_files(Some(files)));
        });
    }

    fn build_content(opened: Opened, window: &mut Window, cx: &mut Context<Self>) -> TabContent {
        match opened {
            Opened::Text(document) => {
                let language = document.syntax().map(|syntax| syntax.language().name);
                let editor = cx.new(|cx| Editor::new(document, window, cx));
                let view = editor.clone();
                cx.defer_in(window, move |area, _, cx| {
                    view.update(cx, |editor, _| editor.set_client_plugins(area.plugins.clone()));
                    if let Some(language) = language
                        && jolt_plugins::client::handles_language(language)
                        && let Err(error) = area.plugins.borrow_mut().activate_language(language)
                    {
                        log::error!("Cannot activate plugins for {language}: {error:#}");
                    }
                });
                // `FileEditorManager.getAllEditors`, for Cyclic Expand Word.
                let (area, own) = (cx.weak_entity(), editor.entity_id());
                let others = move |cx: &App| {
                    let Some(area) = area.upgrade() else { return Vec::new() };
                    let contents = area.read(cx).tabs.iter().flat_map(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values()));
                    let editors = contents.filter_map(|content| match content {
                        TabContent::Editor(editor) if editor.entity_id() != own => Some(editor),
                        _ => None,
                    });
                    editors.map(|editor| editor.read(cx).document().clone()).collect()
                };
                editor.update(cx, |editor, _| editor.set_other_texts(std::rc::Rc::new(others)));
                Self::set_project_files(&editor, cx);
                // The status bar shows the caret position.
                let mut line = 0;
                cx.observe(&editor, move |this, editor, cx| {
                    let caret = editor.read(cx).caret();
                    if std::mem::replace(&mut line, caret.line) != caret.line
                        && let Some(path) = this.path_of(&editor)
                    {
                        this.places.moved(&crate::place_history::Place::new(path, caret.line, caret.column));
                    }
                    cx.notify()
                })
                .detach();
                cx.subscribe(&editor, |this, editor, event, cx| match event {
                    // FileEditorManagerImpl.fileUpdateChannel promotes modified documents.
                    EditorEvent::DocumentChanged(change) => {
                        if let Some(tab) = this.tabs.iter_mut().chain(&mut this.documents).find(|tab| {
                            std::iter::once(&tab.content)
                                .chain(tab.mirrors.values())
                                .any(|c| matches!(c,TabContent::Editor(e) if *e==editor))
                        }) {
                            for content in std::iter::once(&tab.content).chain(tab.mirrors.values()) {
                                let TabContent::Editor(other) = content else { continue };
                                if *other == editor {
                                    continue;
                                }
                                other.update(cx, |other, cx| other.follow_document(&editor, change, cx));
                            }
                            tab.preview = false;
                            let was_unsaved = tab.dirty();
                            tab.record(this.recovery_dir.as_deref(), cx);
                            if tab.dirty() != was_unsaved {
                                cx.emit(EditorAreaEvent::UnsavedChanged);
                            }
                            // `LocalLineStatusTracker` follows the document's changes.
                            let path = tab.path.clone();
                            this.bookmarks.update(cx, |bookmarks, cx| bookmarks.text_changed(&path, change, cx));
                            this.refresh_line_status(&path, cx);
                            this.note_change(&path, cx);
                            this.notify_find(&path, &editor, change, cx);
                            this.drop_lost_redos(&files::Stored::Disk(path.clone()), cx);
                            cx.notify();
                        }
                    }
                    EditorEvent::DocumentFollowed | EditorEvent::HistoryChanged => {}
                    // Only a comparison has any.
                    EditorEvent::OverUnchanged(_) | EditorEvent::UnchangedClicked(_) | EditorEvent::LineNumberClicked(_) => {}
                    EditorEvent::ReplaceBeside { beside, name, edits } => {
                        this.replace_beside(&editor, beside, name.clone(), edits.clone(), cx);
                    }
                    // `trackMouseClick`: a press in the editor closes the marker popup.
                    EditorEvent::MousePressed => this.close_line_status_popup(cx),
                    EditorEvent::Navigated { from } => this.left(&editor, from.clone()),
                    EditorEvent::DragFocused => {
                        let shows = |content: &TabContent| matches!(content, TabContent::Editor(e) if *e == editor);
                        let place = this.tabs.iter().enumerate().find_map(|(index, tab)| {
                            let mirror = tab.mirrors.iter().find(|(_, content)| shows(content)).map(|(side, _)| *side);
                            shows(&tab.content).then_some(tab.side).or(mirror).map(|side| (index, side))
                        });
                        if let Some((index, side)) = place {
                            this.choose_side(index, side);
                            this.select_group(index);
                            cx.notify();
                        }
                    }
                    EditorEvent::ShowCodeLens(shown) => {
                        let settings = jolt_editor::EditorSettings::get(cx);
                        cx.set_global(jolt_editor::EditorSettings { code_lens: *shown, ..settings });
                        jolt_settings::save(cx);
                    }
                    EditorEvent::HideCodeLenses { all } => {
                        let mut settings = jolt_editor::GeneralSettings::get(cx);
                        *if *all { &mut settings.code_vision } else { &mut settings.server_lenses } = false;
                        cx.set_global(settings);
                        jolt_settings::save(cx);
                        cx.refresh_windows();
                    }
                    EditorEvent::ToggleProblems | EditorEvent::WentToProblem(_) => {
                        let Some(path) = this.path_of(&editor) else { return };
                        cx.emit(match event {
                            EditorEvent::WentToProblem(problem) => EditorAreaEvent::WentToProblem(path, problem.clone()),
                            _ => EditorAreaEvent::ToggleProblems(path),
                        });
                    }
                    EditorEvent::UndoCommand { id, redo } => {
                        let (area, editor, id, redo) = (cx.weak_entity(), editor.clone(), *id, *redo);
                        cx.defer(move |cx| {
                            let Some(area) = area.upgrade() else { return };
                            cx.with_window(area.entity_id(), |window, cx| {
                                area.update(cx, |area, cx| area.undo_command(id, redo, Some(&editor), window, cx))
                            });
                        });
                    }
                    EditorEvent::FontSizeChanged => this.show_zoom_indicator(editor, cx),
                    EditorEvent::FontSizeOfAllChanged => jolt_settings::save(cx),
                    EditorEvent::OpenSettings(page) => this.open_settings(page, cx),
                    // Only text fields have values.
                    EditorEvent::ValueChosen(_) => {}
                    EditorEvent::ChooseExpression(_) => crate::target_chooser::on_event(&editor, event, cx),
                    EditorEvent::EditLiveTemplate(template) => {
                        let (area, root, template) = (cx.weak_entity(), this.root.clone(), template.clone());
                        cx.defer(move |cx| {
                            let Some(area) = area.upgrade() else { return };
                            cx.with_window(area.entity_id(), |window, cx| jolt_settings::edit_live_template(&root, &template, window, cx));
                        });
                    }
                    EditorEvent::EditPostfixTemplate(group, form) => {
                        let (area, root, group, form) = (cx.weak_entity(), this.root.clone(), *group, form.clone());
                        cx.defer(move |cx| {
                            let Some(area) = area.upgrade() else { return };
                            cx.with_window(area.entity_id(), |window, cx| {
                                jolt_settings::edit_postfix_template(&root, group, &form, window, cx)
                            });
                        });
                    }
                    EditorEvent::FindAll(text, options) => {
                        let Some(path) = this.path_of(&editor) else { return };
                        let request = crate::find_files::FindRequest::in_file(path, this.root.clone(), text.clone(), *options, cx);
                        cx.emit(EditorAreaEvent::ShowUsages(crate::usage_view::UsageSearch::Find(request)));
                    }
                    EditorEvent::LineStatusPopup { range, anchor } => {
                        let (range, anchor) = (*range, *anchor);
                        let Some(path) = this.path_of(&editor) else { return };
                        let owner = cx.weak_entity();
                        cx.defer(move |cx| {
                            cx.with_window(editor.entity_id(), |window, cx| {
                                let _ = owner.update(cx, |this, cx| match anchor {
                                    Some(_) => this.show_line_status_popup(&editor, &path, range, anchor, window, cx),
                                    None => this.scroll_and_show_change(&editor, &path, range, window, cx),
                                });
                            });
                        });
                    }
                    EditorEvent::BookmarkClicked { line, click } => {
                        if let Some(path) = this.path_of(&editor) {
                            this.bookmark_clicked(&editor, &path, *line, *click, cx)
                        }
                    }
                    EditorEvent::PreviewCommand(selected) => {
                        let Some(path) = this.path_of(&editor) else { return };
                        this.command_preview.show(path, selected.clone(), cx);
                    }
                    EditorEvent::ToggleCommandPreview => this.command_preview.toggle(cx),
                    EditorEvent::AnnotationPopup { position, line } => {
                        let (position, line, owner) = (*position, *line, cx.weak_entity());
                        cx.defer(move |cx| {
                            cx.with_window(editor.entity_id(), |window, cx| {
                                owner
                                    .update(cx, |this, cx| {
                                        crate::annotate::menu::show(
                                            this,
                                            |this| &mut this.context_menu,
                                            &editor,
                                            line,
                                            false,
                                            position,
                                            window,
                                            cx,
                                        );
                                    })
                                    .ok();
                            });
                        });
                    }
                    EditorEvent::StickyLinesPopup { position } => {
                        let (position, owner) = (*position, cx.weak_entity());
                        cx.defer(move |cx| {
                            cx.with_window(editor.entity_id(), |window, cx| {
                                owner.update(cx, |this, cx| this.show_sticky_lines_popup(editor, position, window, cx)).ok();
                            });
                        });
                    }
                    EditorEvent::ContentPopup { position } | EditorEvent::GutterPopup { position, .. } => {
                        let gutter = match event {
                            EditorEvent::GutterPopup { line, bookmark, .. } => Some((*line, *bookmark)),
                            _ => None,
                        };
                        let position = *position;
                        let owner = cx.weak_entity();
                        // The editor can move between frames while the owning
                        // area's main window stays put.
                        cx.defer(move |cx| {
                            cx.with_window(editor.entity_id(), |window, cx| {
                                let _ = owner.update(cx, |this, cx| match gutter {
                                    Some((line, true)) => this.show_bookmark_popup(editor, line, position, window, cx),
                                    Some((line, false)) => this.show_gutter_popup(editor, line, position, window, cx),
                                    None => this.show_editor_popup(editor, position, window, cx),
                                });
                            });
                        });
                    }
                })
                .detach();
                TabContent::Editor(editor)
            }
            Opened::TooLarge { size } => {
                TabContent::Notice(format!("The file is too large to open in the editor ({:.1} MB)", size as f64 / (1024. * 1024.)).into())
            }
            Opened::Image(bytes) => TabContent::Image(cx.new(|cx| image_viewer::ImageViewer::new(bytes, cx))),
            Opened::Binary => TabContent::Notice("The file is not text".into()),
            Opened::Error(error) => TabContent::Notice(format!("Cannot open the file: {error}").into()),
        }
    }

    /// Selects tab `index` and focuses its editor.
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // `trackFileEditorChange`: another tab closes the marker popup.
        self.close_line_status_popup(cx);
        // `HintManagerImpl.MyEditorManagerListener`.
        if self.active != Some(index) {
            for tab in &self.tabs {
                for content in std::iter::once(&tab.content).chain(tab.mirrors.values()) {
                    if let TabContent::Editor(editor) = content {
                        editor.update(cx, |editor, cx| editor.hide_hints(cx));
                    }
                }
            }
        }
        self.select_group(index);
        match self.tabs.get(index).map(|tab| &tab.content) {
            Some(TabContent::Editor(editor)) => window.focus(&editor.focus_handle(cx), cx),
            Some(TabContent::Image(viewer)) => window.focus(&viewer.focus_handle(cx), cx),
            Some(TabContent::Log(log)) => window.focus(&log.view.read(cx).table().focus_handle(cx), cx),
            _ => window.focus(&self.focus_handle, cx),
        }
        if let Some(path) = self.tabs.get(index).map(|tab| tab.path.clone()) {
            self.track_line_status(&path, cx);
        }
        cx.notify();
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        for side in std::iter::once(self.tabs[index].side).chain(self.tabs[index].mirrors.keys().copied()).collect::<Vec<_>>() {
            self.select_neighbor(index, side, cx);
        }
        self.keep_view(index, cx);
        self.note_closed(index, self.tabs[index].side, cx);
        let tab = self.tabs.remove(index);
        self.diffs_requested.remove(&tab.path);
        let closed_log = match &tab.content {
            TabContent::Log(log) => {
                log.forget(&self.root);
                Some(DiffSource::Log(log.view.entity_id()))
            }
            _ => None,
        };
        if tab.is_diff() {
            // The closing may be part of a save.
            let area = cx.entity();
            cx.defer(move |cx| {
                cx.with_window(area.entity_id(), |window, cx| area.update(cx, |this, cx| this.release_compared(None, window, cx)));
            });
        }
        let was_active = self.active == Some(index);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(active) if active == index && self.tabs.iter().any(|t| t.in_side(tab.side)) => {
                self.active = None;
                let selected = self.selected(tab.side);
                if let Some(selected) = selected {
                    self.choose_side(selected, tab.side);
                }
                selected
            }
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
        self.normalize_groups();
        if was_active && self.active.is_none() {
            let side = self.groups.in_place_of(tab.side);
            if let Some(i) = self.selected(side) {
                self.choose_side(i, side);
                self.select_group(i);
            }
        }
        if let Some(source) = closed_log {
            self.close_preview(&source, cx);
        }
        cx.notify();
    }

    /// Tells the empty text whether the Project tool window shows (`isToolwindowVisible`).
    pub(crate) fn set_project_view_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.project_view_visible != visible {
            self.project_view_visible = visible;
            cx.notify();
        }
    }

    /// The open files, in the order of the tabs of each group.
    pub(crate) fn tab_paths(&self) -> Vec<MachinePathBuf> {
        let mut paths: Vec<MachinePathBuf> = Vec::new();
        for index in self.sides().into_iter().flat_map(|side| tab_order::unsorted_members(&self.tabs, side)) {
            if !paths.contains(&self.tabs[index].path) {
                paths.push(self.tabs[index].path.clone());
            }
        }
        paths
    }

    /// The files in the tabs.
    pub(crate) fn files(&self) -> impl Iterator<Item = MachinePathBuf> + '_ {
        self.tabs.iter().filter(|tab| tab.is_file()).map(|tab| self.root.join(&tab.path))
    }

    /// Closes the tabs of `files`, except where one can't be saved.
    pub(crate) fn close_files(&mut self, files: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        for side in self.sides() {
            self.close_where(side, |_, tab| tab.is_file() && files.contains(&root.join(&tab.path)), window, cx);
        }
    }

    /// `CloseEditorAction` on tab `index`.
    pub(crate) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place(cx);
        if self.close_view(index, window, cx) {
            return self.left_tab(place);
        }
        let path = self.tabs[index].path.clone();
        self.once_saved(path.clone(), window, cx, move |this, is_saved, window, cx| {
            if !is_saved {
                return;
            }
            if let Some(index) = this.tabs.iter().position(|tab| tab.path == path) {
                this.close(index, cx);
            }
            this.left_tab(place);
            this.focus_active(window, cx);
        });
    }

    /// Closes the tabs `close` picks by index of those that aren't pinned.
    fn close_unpinned(&mut self, side: usize, close: impl Fn(usize, &EditorTab) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_where(side, |index, tab| !tab.pinned_in(side) && close(index, tab), window, cx);
    }

    /// Closes the tabs `close` picks, keeping the others' order (`CloseAllEditorsAction.closeTabs`).
    fn close_where(&mut self, side: usize, close: impl Fn(usize, &EditorTab) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place(cx);
        let doomed: Vec<MachinePathBuf> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, tab)| tab.in_side(side) && close(*index, tab))
            .map(|(_, tab)| tab.path.clone())
            .collect();
        // Those that another group shows, too, stay open.
        let is_closed = |path: &&MachinePathBuf| self.tabs.iter().any(|tab| tab.path == **path && tab.mirrors.is_empty());
        let to_save = doomed.iter().filter(is_closed).cloned().map(files::Stored::Disk).collect();
        self.save_or_tell(to_save, window, cx, move |this, _, window, cx| {
            this.close_saved(side, doomed, cx);
            this.left_tab(place);
            this.focus_active(window, cx);
        });
    }

    /// Closes the tabs of files in a group, up to one that isn't saved.
    fn close_saved(&mut self, side: usize, doomed: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        for path in doomed {
            if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
                self.select_neighbor(index, side, cx);
                if !self.tabs[index].mirrors.is_empty() {
                    self.note_closed(index, side, cx);
                    self.remove_view(index, side);
                    self.normalize_groups();
                    continue;
                }
                if self.tabs[index].dirty() {
                    break;
                }
                self.close(index, cx);
            }
        }
        if let Some(i) = self.selected(side) {
            self.choose_side(i, side);
            self.select_group(i)
        }
    }

    pub(crate) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active {
            Some(active) => self.activate(active, window, cx),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    /// Closes the editors of deleted files, unsaved changes and all, as `FileEditorManagerImpl`
    /// closes a file's editors before its deletion.
    pub(crate) fn close_missing(&mut self, cx: &mut Context<Self>) {
        let tabs = self.tabs.iter().filter(|tab| tab.is_file()).map(|tab| tab.path.clone());
        let paths = tabs.chain(self.documents.iter().map(|document| document.path.clone())).collect();
        let kinds = Kinds::read(&self.root, paths, cx);
        workers::detach(workers::then(kinds, self, cx, |this, kinds, cx| {
            while let Some(index) = this.tabs.iter().position(|tab| tab.is_file() && kinds.is_gone(&tab.path)) {
                this.close(index, cx);
            }
            this.documents.retain(|document| !kinds.is_gone(&document.path));
        }));
    }

    /// Follows a file or folder that moved from `old` to `new`: its editors, and those of the
    /// files in it, show the new path and name (the virtual file keeps its editors as it is renamed).
    pub(crate) fn renamed(&mut self, old: &MachinePath, new: &MachinePath, cx: &mut Context<Self>) {
        for path in self
            .history
            .recent
            .iter_mut()
            .chain(self.closed.iter_mut().map(|old| &mut old.path))
            .chain(self.groups.selected.values_mut())
            .chain(self.history.views.iter_mut().map(|(path, _)| path))
            .chain(self.places.paths())
        {
            if let Ok(rest) = path.strip_prefix(old) {
                *path = if rest.as_os_str().is_empty() { new.to_owned() } else { new.join(rest) };
            }
        }
        self.bookmarks.update(cx, |bookmarks, cx| bookmarks.renamed(old, new, cx));
        jolt_settings::encodings::moved(&self.root, old, new);
        let access = self.read_only_handler(cx.weak_entity());
        for tab in self.tabs.iter_mut().chain(&mut self.documents) {
            let Ok(rest) = tab.path.strip_prefix(old) else { continue };
            tab.path = if rest.as_os_str().is_empty() { new.to_path_buf() } else { new.join(rest) };
            if tab.dirty() {
                tab.record(self.recovery_dir.as_deref(), cx);
            }
            tab.name = tab.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().into();
            tab.icon = file_icon_for(&tab.path);
            tab.give_access(&access, cx);
            if let TabContent::Editor(editor) = &tab.content {
                let path = tab.path.clone();
                editor.update(cx, |editor, cx| editor.set_language(&path, cx));
            }
        }
        cx.notify();
    }

    pub(crate) fn edit_menu_state(&self, window: &Window, cx: &App) -> Option<jolt_editor::EditMenuState> {
        match &self.tabs.get(self.active?)?.content {
            TabContent::Editor(editor) => {
                let editor = editor.read(cx);
                let state = editor.edit_menu_state(window, cx)?;
                Some(jolt_editor::EditMenuState { breadcrumbs: breadcrumbs::has_breadcrumbs(editor, cx), ..state })
            }
            TabContent::Diff(diff) => diff.view.read(cx).viewer().read(cx).edit_menu_state(window, cx),
            TabContent::Image(_) | TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Log(_) => None,
        }
    }

    /// `AnnotateToggleAction`: annotates the open file with its Git blame, off the main thread,
    /// or closes the annotation it shows.
    pub(crate) fn toggle_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else { return };
        let TabContent::Editor(editor) = &tab.content else { return };
        let editor = editor.clone();
        if editor.read(cx).has_annotation() {
            editor.update(cx, |editor, cx| editor.set_annotation(None, cx));
            return;
        }
        let revision = tab.revision.as_ref().map(|revision| revision.hash().to_owned());
        crate::annotate::annotate(&editor, tab.file_path().to_path_buf(), revision, cx);
    }

    /// The gutter's popup menu (`IdeActions.GROUP_EDITOR_GUTTER`), its actions presented for
    /// the file (`AnAction.update`): what Jolt does not do yet is disabled, and what does not
    /// apply is hidden.
    fn show_gutter_popup(
        &mut self,
        editor: Entity<Editor>,
        line: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.path_of(&editor) else { return };
        // `AnnotateVcsVirtualFileAction` for a file's revision.
        if self.revisions.get(&path).is_some() {
            return self.show_gutter_popup_with(editor, path, true, line, position, window, cx);
        }
        let info = FileInfo::read(&path, None, cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_gutter_popup_with(editor, path, info.has_history(), line, position, window, cx);
        };
        ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn show_gutter_popup_with(
        &mut self,
        editor: Entity<Editor>,
        path: MachinePathBuf,
        has_history: bool,
        line: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.gutter_entries(&editor, &path, has_history, line, cx);
        let (file, marked) = (path.clone(), editor.clone());
        ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| {
                if !this.perform_on_line_bookmark(&id, &marked, &path, line, window, cx) {
                    window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx)
                }
            },
            window,
            cx,
        );
        let entries =
            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.gutter_entries(&editor, &file, has_history, line, cx);
        ContextMenu::keep_for_toggles(self, |this| &mut this.context_menu, entries, window, cx);
    }

    /// `has_history` is whether there is something to annotate.
    fn gutter_entries(
        &self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        has_history: bool,
        line: usize,
        cx: &App,
    ) -> Vec<jolt_ui::popup_menu::MenuEntry> {
        let bookmark = self.line_bookmark_state(path, line, cx);
        let is_revision = self.revisions.get(path).is_some();
        let annotated = editor.read(cx).has_annotation();
        let line_numbers = jolt_editor::EditorSettings::get(cx).line_numbers;
        let has_breadcrumbs = breadcrumbs::has_breadcrumbs(editor.read(cx), cx);
        present(ActionGroups::entries_at("EditorGutterPopupMenu", "ICON_NAVIGATION_SECONDARY_BUTTON", cx), &|item| {
            match item.id.as_ref() {
                "Annotate" => return crate::context_menus::present_annotate(item, has_history, annotated),
                // Jolt's bookmarks are for files on the disk.
                id if crate::bookmarks::is_action(id) => {
                    let shown = bookmark.present_item(item, cx);
                    (item.enabled, item.unported) = (item.enabled && !is_revision, is_revision);
                    return shown;
                }
                "EditorToggleUseSoftWraps" => {
                    item.set_enabled(true);
                    item.icon = if editor.read(cx).soft_wraps() { MenuIcon::Checked } else { MenuIcon::Unchecked };
                }
                "EditorGutterPopupMenu.Appearance" => item.set_enabled(true),
                "EditorGutterToggleGlobalLineNumbers" => {
                    item.set_enabled(true);
                    item.icon = if line_numbers { MenuIcon::Checked } else { MenuIcon::Unchecked };
                }
                "XDebugger.Show.Breakpoints.Over.Line.Numbers" => item.icon = MenuIcon::Checked,
                "EditorGutterToggleGlobalIndentLines" | "EditorGutterToggleGlobalStickyLines" => {
                    let settings = jolt_editor::EditorSettings::get(cx);
                    let checked =
                        if item.id == "EditorGutterToggleGlobalIndentLines" { settings.indent_guides } else { settings.sticky_lines };
                    item.set_enabled(true);
                    item.icon = if checked { MenuIcon::Checked } else { MenuIcon::Unchecked };
                }
                "EditorBreadcrumbsSettings" => item.set_enabled(true),
                "ConfigureSoftWraps" | "ShowGutterIconsSettings" => {}
                id => {
                    let Some(shown) = has_breadcrumbs else { return false };
                    let Some(checked) = breadcrumbs::is_chosen(id, shown, cx) else { return false };
                    item.set_enabled(true);
                    item.icon = if checked { MenuIcon::Checked } else { MenuIcon::Unchecked };
                }
            }
            true
        })
    }

    /// The editor's popup menu: its file actions (the Git group's) go to the workbench with the
    /// editor's file, the others to the editor, which takes them or leaves them to the IDE.
    fn show_editor_popup(&mut self, editor: Entity<Editor>, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let info = self.tab_info(self.tab_of(&editor), cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_editor_popup_with(editor, info, position, window, cx);
        };
        ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_editor_popup_with(
        &mut self,
        editor: Entity<Editor>,
        info: FileInfo,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (entries, file_actions, path) = self.editor_popup(&editor, info.clone(), cx);
        let of_file = info.clone();
        ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| match &path {
                Some(path) if file_actions.contains(&id) => {
                    cx.emit(EditorAreaEvent::FileAction { id, path: path.clone(), info: of_file.clone() })
                }
                _ => {
                    this.shows_actions_from_menu = id == "ShowIntentionActions";
                    window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx)
                }
            },
            window,
            cx,
        );
        let entries = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.editor_popup(&editor, info.clone(), cx).0;
        ContextMenu::keep_for_toggles(self, |this| &mut this.context_menu, entries, window, cx);
    }

    /// The entries of the editor's popup menu, the file actions among them, and the editor's file
    /// (`CommonDataKeys.VIRTUAL_FILE`).
    fn editor_popup(
        &self,
        editor: &Entity<Editor>,
        info: FileInfo,
        cx: &App,
    ) -> (Vec<jolt_ui::popup_menu::MenuEntry>, std::collections::HashSet<gpui::SharedString>, Option<MachinePathBuf>) {
        let file = self.tab_of(editor).map(|tab| self.file_context(tab, info, cx));
        let editor = editor.read(cx);
        let (entries, file_actions) = crate::context_menus::editor_menu(
            editor.can_fold_selection(),
            editor.has_selection(),
            editor.column_mode(),
            editor.refactorings(cx),
            file.as_ref(),
            cx,
        );
        (entries, file_actions, file.map(|file| file.path))
    }

    /// The tab that shows the editor.
    fn tab_of(&self, editor: &Entity<Editor>) -> Option<&EditorTab> {
        let shows = |content: &TabContent| matches!(content, TabContent::Editor(shown) if shown == editor);
        self.tabs.iter().find(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values()).any(shows))
    }

    fn close_label(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(side) = self.floating_side(window) {
            self.close_floating(side, window, cx);
            return;
        }
        self.close_tab(index, window, cx);
    }

    pub(crate) fn perform_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.window_index(window) else { return };
        let tab = &self.tabs[index];
        let content = self.floating_side(window).and_then(|side| tab.mirrors.get(&side)).unwrap_or(&tab.content);
        let TabContent::Editor(editor) = content else { return };
        crate::goto_line_dialog::show(&editor.clone(), window, cx);
    }

    fn perform(&mut self, action: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_diff().filter(|_| self.floating_side(window).is_none()) {
            if matches!(action.id.as_ref(), "CloseContent" | "EditorEscape") {
                self.close_diff(index, window, cx)
            } else {
                cx.propagate()
            }
            return;
        }
        let Some(tab) = self.window_index(window).and_then(|i| self.tabs.get(i)) else { return cx.propagate() };
        if let TabContent::Image(viewer) = &tab.content
            && viewer.focus_handle(cx).is_focused(window)
            && tab.is_file()
        {
            match action.id.as_ref() {
                "$Cut" | "RenameElement" | "RenameFile" | "Move" | "CopyElement" => {
                    cx.emit(EditorAreaEvent::FileAction {
                        id: action.id.clone(),
                        path: tab.path.clone(),
                        info: FileInfo::without_git(false),
                    });
                    return;
                }
                "Images.EditExternally" => return crate::context_menus::open_in_associated_application(&tab.path, cx),
                _ => {}
            }
        }
        match action.id.as_ref() {
            "CloseContent" => self.close_tab(self.active.unwrap(), window, cx),
            "Annotate" => self.toggle_annotation(cx),
            "RevealIn" => crate::context_menus::reveal(&tab.path, cx),
            crate::context_menus::OPEN_IN_TERMINAL => cx.emit(EditorAreaEvent::OpenInTerminal(tab.path.clone())),
            crate::file_path_popup::ACTION => {
                let TabContent::Editor(editor) = &tab.content else { return cx.propagate() };
                let (path, place) = (tab.path.clone(), crate::file_path_popup::PopupPlace::at_caret(editor.read(cx), cx));
                crate::file_path_popup::show(self, |this| &mut this.context_menu, &path, None, place, window, cx);
            }
            "OpenInAssociatedApplication" => crate::context_menus::open_in_associated_application(&tab.path, cx),
            "VcsShowNextChangeMarker" | "VcsShowPrevChangeMarker" | "VcsShowCurrentChangeMarker" => {
                self.go_to_change_marker(&action.id, window, cx)
            }
            "Vcs.RollbackChangedLines" | "Vcs.ShowDiffChangedLines" => self.act_on_selected_changes(&action.id, window, cx),
            "GotoLine" => self.perform_goto_line(window, cx),
            id if sticky_lines::ACTIONS.contains(&id) => {
                let TabContent::Editor(editor) = &tab.content else { return cx.propagate() };
                self.perform_sticky_lines(id, &editor.clone(), window, cx);
            }
            // `DisableCodeFloatingToolbarAction`.
            jolt_editor::selection_toolbar::DISABLE => {
                jolt_settings::set_advanced(&HIDE_SELECTION_TOOLBAR, Value::Flag(true), cx);
            }
            id if breadcrumbs::ACTIONS.contains(&id) => {
                let content = self.floating_side(window).and_then(|side| tab.mirrors.get(&side)).unwrap_or(&tab.content);
                let TabContent::Editor(editor) = content else { return cx.propagate() };
                self.perform_breadcrumbs(id, &editor.clone(), cx);
            }
            id if crate::bookmarks::is_action(id) => {
                let content = self.floating_side(window).and_then(|side| tab.mirrors.get(&side)).unwrap_or(&tab.content);
                let TabContent::Editor(editor) = content else { return cx.propagate() };
                let (path, editor) = (tab.path.clone(), editor.clone());
                let line = editor.read(cx).caret().line;
                self.perform_on_line_bookmark(id, &editor, &path, line, window, cx);
            }
            "GotoCustomRegion" => {
                let TabContent::Editor(editor) = &tab.content else { return };
                crate::target_chooser::show_named_regions(&editor.clone(), window, cx);
            }
            "PasteMultiple" => crate::content_chooser::paste_from_history(&self.root, window, cx),
            "CompareClipboardWithSelection" => {
                let TabContent::Editor(editor) = &tab.content else { return };
                let view = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::new(&tab.path, editor, window, cx));
                let path = tab.path.clone();
                self.show_diff(view, [None, Some(&path)], window, cx);
            }
            "ReplaceInPath" | "FindInPath" | "FindSelectionInPath" => {
                // `FindInProjectUtil.setDirectoryName`: with an editor, its file's folder only joins the
                // recent directories.
                let editor = matches!(tab.content, TabContent::Editor(_));
                let path = tab.path.clone();
                if editor && let Some(parent) = path.parent().filter(|parent| crate::files::is_folder(parent, cx)) {
                    jolt_editor::FindHistory::remember(
                        window.window_handle().window_id(),
                        crate::find_files::RECENT_DIRECTORIES,
                        parent.display().to_string(),
                        cx,
                    );
                }
                self.find_in(None, action.id == "ReplaceInPath", window, cx);
            }
            "$SearchWeb" => {
                let TabContent::Editor(editor) = &tab.content else { return };
                if let Some(text) = editor.read(cx).selected_text() {
                    crate::editor_actions::search_web(text, cx);
                }
            }
            "Generate" => {
                let TabContent::Editor(editor) = &tab.content else { return };
                let position = editor.read(cx).popup_position(cx);
                // GenerateGroup has no applicable generators in a plain text editor.
                let entries = jolt_ui::list_popup::empty_menu();
                ContextMenu::show_list(
                    self,
                    |this| &mut this.context_menu,
                    Some("Generate".into()),
                    entries,
                    position,
                    |_, _, _, _| {},
                    window,
                    cx,
                );
            }
            "ShowIntentionActions" => {
                let TabContent::Editor(editor) = &tab.content else { return };
                self.show_context_actions(editor.clone(), tab.path.clone(), window, cx);
            }
            "CopyReference" => {
                let TabContent::Editor(editor) = &tab.content else { return cx.propagate() };
                // CopyReferenceAction without a language provider: FqnUtil's project-relative
                // path (absolute outside the project) followed by the one-based line.
                let path = tab.path.strip_prefix(&self.root).unwrap_or(&tab.path);
                let line = editor.read(cx).caret().line + 1;
                jolt_ui::clipboard::write(format!("{}:{line}", path.display()), cx);
            }
            _ => cx.propagate(),
        }
    }

    /// Whether the editor of `path` shows its annotation.
    pub(crate) fn is_annotated(&self, path: &MachinePath, cx: &App) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.path == path && matches!(&tab.content, TabContent::Editor(editor) if editor.read(cx).has_annotation()))
    }

    /// The open file's path relative to the project root, for the status bar breadcrumbs.
    /// The selected tab's file from the project's folder; none for a comparison or a revision.
    pub fn active_path(&self) -> Option<&MachinePath> {
        let tab = self.tabs.get(self.active?).filter(|tab| tab.is_file())?;
        Some(tab.path.strip_prefix(&self.root).unwrap_or(&tab.path))
    }

    /// The selected tab's file for the navigation bar: its own, or the file of a comparison's
    /// current side (the other side's when that one has none). The log has none.
    pub(crate) fn active_file(&self, cx: &App) -> Option<DiffFile> {
        let tab = self.tabs.get(self.active?)?;
        match &tab.content {
            TabContent::Diff(diff) => {
                let side = diff.view.read(cx).current_side(cx).min(1);
                diff.files[side].clone().or_else(|| diff.files[1 - side].clone())
            }
            TabContent::Log(_) => None,
            _ => Some(DiffFile { path: tab.file_path().to_path_buf(), icon: tab.icon, local: tab.is_file() }),
        }
    }

    /// The selected tab, by its file (a comparison's own path).
    pub(crate) fn active_tab(&self) -> Option<&MachinePath> {
        self.tabs.get(self.active?).map(|tab| tab.path.as_path())
    }

    /// `EditorTabPresentationUtil.getEditorTabTitle`: a comparison's own title, or the file's name,
    /// told apart from the other open files' (`doGetUniqueNameEditorTabTitle`), without its extension
    /// when tabs hide them (`getEditorTabText`).
    fn tab_title(&self, index: usize, cx: &App) -> SharedString {
        let Some(tab) = self.tabs.get(index) else { return SharedString::default() };
        if !tab.has_file() {
            return tab.name.clone();
        }
        let options = TabOptions::get(cx);
        let name = if options.directories { self.unique_name(tab) } else { tab.name.to_string() };
        let name = match name.rsplit_once('.') {
            Some((stem, _)) if !options.extensions && !stem.is_empty() && !stem.ends_with(std::path::MAIN_SEPARATOR) => stem.to_owned(),
            _ => name,
        };
        // `VcsFileEditorTabTitleProvider`.
        tab.revision.as_ref().map_or(name.clone(), |revision| revision.named(&name)).into()
    }

    /// The name of a tab's file, told apart from the other open files'.
    fn unique_name(&self, tab: &EditorTab) -> String {
        let files = self.tabs.iter().filter(|tab| tab.has_file()).map(EditorTab::file_path);
        jolt_text::unique_names::unique_name_among(&self.root, tab.file_path(), files)
    }

    /// The selected tab's part of the frame's title (`PlatformFrameTitleBuilder.getFileTitle`): its
    /// tab title (`EditorTabPresentationUtil.getEditorTabTitle`, a comparison's own), or for a file
    /// outside the project its path from the home folder (`FileUtil.getLocationRelativeToUserHome`).
    /// With `full_paths` (`UISettings.fullPathsInWindowHeader`) it is the file's path.
    pub(crate) fn file_title(&self, full_paths: bool, cx: &App) -> Option<String> {
        let tab = self.tabs.get(self.active?)?;
        if !tab.has_file() {
            return Some(tab.name.to_string());
        }
        let title = self.tab_title(self.active?, cx);
        // `getCustomEditorTabTitle`: a revision's title where it isn't the file's name alone.
        if tab.revision.as_ref().is_some_and(|revision| revision.name() != *title) {
            return Some(title.to_string());
        }
        let path = self.root.join(tab.file_path());
        Some(if full_paths {
            path.display().to_string()
        } else if tab.is_file() && path.starts_with(&self.root) {
            self.tab_title(self.active?, cx).to_string()
        } else {
            crate::search_everywhere::user_home_relative(&path)
        })
    }

    /// `FilenameToolbarWidgetAction.updatePresentationFromFile` for the selected file, while its widget shows.
    pub(crate) fn file_widget(&self, full_paths: bool, cx: &App) -> Option<crate::main_toolbar::FileWidget> {
        if !full_paths && !TabOptions::get(cx).hidden() {
            return None;
        }
        let index = self.active?;
        let tab = self.tabs.get(index)?;
        let theme = cx.theme();
        let (name, color) = if !tab.has_file() {
            (tab.name.to_string(), None)
        } else {
            let status = FileStatuses::of(&tab.path, cx);
            let dark_toolbar = !theme.is_dark() && crate::main_toolbar::has_dark_background(theme);
            let color = status.map(|status| match dark_toolbar {
                true => crate::file_statuses::dark_status_color(status),
                false => crate::file_statuses::status_color(status, theme),
            });
            let name = self.unique_name(tab);
            // `getUniqueEditorTabTitle`.
            let is_custom = tab.revision.is_some() && *name != *tab.name;
            (if is_custom { self.tab_title(index, cx).to_string() } else { name }, color)
        };
        let path = self.file_title(full_paths, cx)?;
        let short = crate::main_toolbar::shorten_file_name(&name);
        Some(crate::main_toolbar::FileWidget {
            icon: tab.icon.into(),
            color,
            text: if full_paths && path != name { format!("{short} [{path}]") } else { short }.into(),
            tooltip: path.into(),
        })
    }

    /// Closes the selected file (`FileEditorManager.closeFile`).
    pub(crate) fn close_shown_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active {
            self.close_tab(index, window, cx);
        }
    }

    /// Has it read what git has of the tab's file. Nothing is known of a tab that shows something else.
    fn tab_info(&self, tab: Option<&EditorTab>, cx: &mut App) -> BoxFuture<'static, FileInfo> {
        match tab.filter(|tab| tab.revision.is_none() && !tab.is_diff() && tab.has_file()) {
            Some(tab) => FileInfo::read(&tab.path, None, cx),
            None => Box::pin(std::future::ready(FileInfo::default())),
        }
    }

    /// The same for the tab at `index`.
    pub(crate) fn info_at(&self, index: usize, cx: &mut App) -> BoxFuture<'static, FileInfo> {
        self.tab_info(self.tabs.get(index), cx)
    }

    /// What the actions see of a tab's file: of a revision no more than where it is.
    fn file_context(&self, tab: &EditorTab, info: FileInfo, cx: &App) -> FileContext {
        match &tab.revision {
            Some(revision) => FileContext::of_revision(revision.path()),
            // `DiffVirtualFileBase`'s name, DiffBundle `label.default.diff.editor.tab.name`.
            None if tab.is_diff() => FileContext::of_tab(&tab.path, "Diff".into()),
            None if !tab.has_file() => FileContext::of_tab(&tab.path, tab.name.clone()),
            None => FileContext::new(&tab.path, info, self.is_annotated(&tab.path, cx)),
        }
    }

    /// What the actions on tab `index` go by, with what [`Self::info_at`] had of its file.
    pub(crate) fn tab_context(&self, index: usize, info: FileInfo, cx: &App) -> Option<crate::context_menus::TabContext> {
        let tab = self.tabs.get(index)?;
        let mut file = self.file_context(tab, info, cx);
        let bookmark = tab.is_file().then(|| BookmarkContext::One(Bookmark::File(tab.path.clone())));
        file.bookmark = BookmarkState::new(bookmark, self.bookmarks.read(cx));
        let mut tabs = self.tabs_state(Some(index), cx);
        // `CloseAllUnmodifiedEditorsAction.isActionEnabled`: in a project under version control.
        let project = self.log.as_ref().is_some_and(|log| log.read(cx).repository().is_some());
        tabs.unmodified &= project || file.vcs.is_some() || tab.revision.is_some();
        Some(crate::context_menus::TabContext { tab: tab.path.clone(), file, tabs })
    }

    /// What the actions on tab `index`, or on the selected one, see.
    pub(crate) fn tabs_state(&self, index: Option<usize>, cx: &App) -> crate::main_menu::TabsState {
        let tab = index.or(self.active).and_then(|index| Some((index, self.tabs.get(index)?)));
        let side = tab.map_or(self.side(), |(_, tab)| tab.side);
        self.tabs_state_in(side, tab.map(|(index, _)| index), cx)
    }

    /// What they see while a tool window has the focus: the tabs of all groups.
    pub(crate) fn tabs_state_outside(&self, cx: &App) -> crate::main_menu::TabsState {
        let mut state = self.tabs_state(None, cx);
        state.outside = true;
        let mut sides = Vec::new();
        self.groups.layout.leaves(&mut sides);
        for side in sides {
            let other = self.tabs_state_in(side, self.selected(side), cx);
            state.unpinned |= other.unpinned;
            state.unmodified |= other.unmodified;
            state.read_only |= other.read_only;
            state.before |= other.before;
            state.after |= other.after;
        }
        state
    }

    fn tabs_state_in(&self, side: usize, index: Option<usize>, cx: &App) -> crate::main_menu::TabsState {
        let mut state = crate::main_menu::TabsState { has_closed: self.has_closed(side), ..Default::default() };
        let Some(index) = index else { return state };
        // `CloseEditorsActionBase.getFilesToClose`.
        let closes_in = |tabs: &[EditorTab], close: &dyn Fn(&EditorTab) -> bool| tabs.iter().any(|tab| tab.in_side(side) && close(tab));
        let closes = |close: &dyn Fn(&EditorTab) -> bool| closes_in(&self.tabs, &|tab| !tab.pinned_in(side) && close(tab));
        state.count = self.tabs.iter().filter(|tab| tab.in_side(side)).count();
        state.unpinned = closes(&|_| true);
        let members = self.members(side, cx);
        let place = members.iter().position(|&member| member == index).unwrap_or_default();
        let unpinned = |&member: &usize| !self.tabs[member].pinned_in(side);
        state.before = members[..place].iter().any(unpinned);
        state.after = members.iter().skip(place + 1).any(unpinned);
        state.unmodified = closes(&|tab| !is_changed(&tab.path, cx));
        state.read_only = closes(&EditorTab::is_read_only);
        state.preview = self.preview(index);
        state.pinned = self.tabs[index].pinned_in(side);
        state.is_single = self.tabs[index].is_single();
        state.has_pins = closes_in(&self.tabs, &|tab| tab.pinned_in(side));
        state.vertical = TabOptions::get(cx).vertical();
        state.split = self.split() && self.groups.layout.contains(side);
        state.groups = self.groups.count();
        state.overflows = self.hides_tabs(side, cx);
        (state.stretches, state.maximizes) = self.splitter_state(side);
        state
    }

    /// `CloseAllUnmodifiedEditorsAction` in the group of the tab in `side`, or of the selected one.
    pub(crate) fn close_unmodified(&mut self, side: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(side) = side.or_else(|| self.active.map(|index| self.tabs[index].side)) else { return };
        let changed: Vec<MachinePathBuf> = self.tabs.iter().filter(|tab| is_changed(&tab.path, cx)).map(|tab| tab.path.clone()).collect();
        self.close_unpinned(side, |_, tab| !changed.contains(&tab.path), window, cx);
    }

    /// A tab label (`EditorTabLabel`): the Islands rounded rectangle behind the file icon, name and
    /// close button. The label fills the tab row; its insets are negative vertically, and the
    /// content is centered in what they give (`Centerizer`).
    ///
    /// A tab is `given` its width when that may be less than it prefers, and is cut off at its left by `before`. It shows the
    /// pointer's `hover` if none is given.
    fn render_tab(
        &self,
        index: usize,
        side: usize,
        geometry: TabGeometry,
        given: Option<Pixels>,
        before: Pixels,
        active: bool,
        hover: Option<Hover>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let tab = self.tabs.get(index);
        let options = TabOptions::get(cx);
        let name = self.tab_title(index, cx);
        let selected = self.selected(side) == Some(index);
        // By its file, as it keeps its state when it changes places.
        let path = tab.map(|tab| tab.path.clone()).unwrap_or_default();
        let id = |part: &str| SharedString::from(format!("{part}-{side}-{}", path.display()));
        let group = id("editor-tab-group");
        let hover = hover.unwrap_or(Hover::Of(group.clone()));

        let text = if selected { editor_tabs::selected_foreground(theme, active) } else { editor_tabs::foreground(theme) };
        let text = tab.and_then(|tab| status_color(tab, cx)).unwrap_or(text);
        let wave = tab.and_then(|tab| ProblemFiles::tab_wave(&tab.path, cx));
        let file = tab.map_or(DIFF_ICON, |tab| tab.icon);
        let pinned = tab.is_some_and(|t| t.pinned_in(side));
        let is_hovered = self.groups.hovered.as_ref().is_some_and(|(hovered, group)| *hovered == path && *group == side);
        let hovered = matches!(hover, Hover::Shown) || matches!(hover, Hover::Of(_)) && is_hovered;
        let layout = geometry.layout(given, &options, LabelState { pinned, hovered, selected });
        let geometry = geometry.fitted(&layout);
        let color = tab.filter(|tab| self.is_non_project(tab)).map(|_| crate::project_view::non_project_color(cx));
        // `paintFadeout`: over the start of a tab that is cut off there, over the end of a name that is cut off before its
        // button, or of the whole tab.
        let border = editor_tabs::TOP_BORDER;
        let lines = border * if selected { 1. } else { 2. };
        let whole = |color: Hsla| (color, border, geometry.height - lines - border * 2.);
        let start_fade = (options.single_row() && before > px(0.) && before < layout.width).then(|| {
            let (color, top, height) = whole(editor_tabs::background(theme));
            fadeout(before, true, color, top, height)
        });
        let fade = layout.fade.map(|end| match end {
            LabelFade::Text => {
                let color = jolt_ui::islands_tab::composed_background(active, hovered, selected, color, theme);
                fadeout(layout.text_end - editor_tabs::FADEOUT_WIDTH, false, color, geometry.component_y, geometry.component_height)
            }
            LabelFade::Label => {
                let (color, top, height) = whole(editor_tabs::background(theme));
                fadeout(layout.width - editor_tabs::FADEOUT_WIDTH, false, color, top, height)
            }
        });
        let label = geometry.content(name.clone(), file, text, wave, (!selected).then_some(hover.clone()), cx);
        let label = div().absolute().left_0().top_0().bottom_0().w(layout.text_end).overflow_hidden().child(label);
        let pill = jolt_ui::islands_tab::pill(geometry.height, options.vertical(), active, selected, color, hover.clone(), theme);
        let pill = div().absolute().left_0().top_0().bottom_0().w(layout.pill_width).child(pill);
        // CloseTab.getIcon checks the action button's hover state independently
        // of the hover that reveals the button on an unselected tab.
        let button_place = layout.close_x.map(|start| start..start + LabelGeometry::ICON_SIZE);
        let button = tab.and_then(|tab| TabButton::of(tab, side, &options)).zip(layout.close_x).map(|(button, close_x)| {
            let tooltip = button.tooltip(options.close, cx).map(jolt_ui::help_tooltip::HelpTooltip::new);
            // The button is as tall as the tab (`TabLabel.actionPanel`).
            let button_group = id("close-tab-group");
            let is_kept = button.is_kept();
            let button_hover = if matches!(hover, Hover::Of(_)) { button_group.clone().into() } else { Hover::Hidden };
            let button = div()
                .id(id("close-tab"))
                .group(button_group.clone())
                .absolute()
                .left(close_x)
                .top_0()
                .h_full()
                .pt(geometry.icon_y)
                .child(button.render(button_hover, cx))
                .when(!selected && !is_kept, |d| hover.style(d.invisible(), |s| s.visible()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.press_tab_button(index, side, event.modifiers().alt, window, cx)
                }));
            match tooltip {
                Some(tooltip) => tooltip.wrap(button, id("close-tab-tip")).into_any_element(),
                None => button.into_any_element(),
            }
        });
        let button_place = button_place.filter(|_| button.is_some());
        let tooltip = tab.map(|tab| self.tab_tooltip(tab, &name, &geometry, layout.text_end.min(layout.width), button_place, cx));

        let tab_bounds = self.tab_bounds.clone();
        let label_element = div()
            .id(id("editor-tab"))
            .when(tab.is_some(), |d| {
                // GPUI copies the source cursor onto the active drag. Keep the
                // dialog's default arrow even over the editor's I-beam.
                let d = d.cursor_default();
                let owner = cx.weak_entity();
                // GPUI drags what has left its row.
                d.when(self.groups.dragged.as_ref().is_some_and(|drag| drag.is_out(&path, side)), |d| {
                    d.on_drag(groups::DragTab(index, side), move |drag, offset, window, cx| {
                        let image = groups::DragImage::start(owner.clone(), *drag, name.clone(), file, offset, window, cx);
                        let _ = owner.update(cx, |area, _| area.groups.image = Some(image.downgrade()));
                        image
                    })
                })
            })
            .group(group.clone())
            .relative()
            .flex_none()
            .w(layout.width)
            .h(geometry.height)
            .when(given.is_some(), |d| d.overflow_hidden())
            // `TabLabel.isHovered`, for a tab that is laid out in another way then. The tab's own hover is its tooltip's.
            .children(layout.is_cut.then(|| {
                let place = (path.clone(), side);
                div().id(id("editor-tab-hover")).absolute().size_full().on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.groups.hovered = Some(place.clone());
                    } else if this.groups.hovered.as_ref() == Some(&place) {
                        this.groups.hovered = None;
                    }
                    cx.notify();
                }))
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        tab_bounds.borrow_mut().insert((index, side), bounds.intersect(&window.content_mask().bounds));
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(pill)
            .child(label)
            .children(button)
            .children(start_fade)
            .children(fade)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.press_tab(index, side, event.position, window);
                    this.groups.closing = event.modifiers.shift;
                    if event.click_count % 2 == 0 && !event.modifiers.shift {
                        this.double_click_tabs(Some(index), cx);
                    }
                }),
            )
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, _, _| this.groups.closing = true))
            // `TabMouseListener.mouseReleased`: the tab under the pointer closes, with ⌥ all but it.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| {
                    if std::mem::take(&mut this.groups.closing) {
                        this.close_clicked_tab(index, side, event.modifiers.alt, window, cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    if std::mem::take(&mut this.groups.closing) {
                        this.close_clicked_tab(index, side, false, window, cx);
                    }
                }),
            )
            .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, _, _, cx| this.end_closing_click(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_closing_click(cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if index >= this.tabs.len() {
                        return;
                    }
                    this.choose_side(index, side);
                    this.tab_popup(index, event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                // `TabMouseListener.mouseClicked`: the file and the folders it is in (`EditorTabKeyImpl.showFinder`).
                if modifiers.platform || !cfg!(target_os = "macos") && modifiers.control {
                    if let Some(path) = this.tabs.get(index).map(|tab| tab.path.clone()) {
                        let place = crate::file_path_popup::PopupPlace::at(event.position());
                        crate::file_path_popup::show(this, |this| &mut this.context_menu, &path, None, place, window, cx);
                    }
                    return;
                }
                // `JBTabsImpl.isSelectionClick`.
                if event.click_count() != 1 || modifiers.shift || modifiers.control || modifiers.alt {
                    return;
                }
                if this.groups.floating.contains_key(&side) {
                    this.focus_side(side, window, cx);
                    return;
                }
                if index < this.tabs.len() && Some(index) != this.active {
                    this.remember(cx)
                }
                this.choose_side(index, side);
                this.activate(index, window, cx)
            }));
        match tooltip {
            Some(tooltip) => tooltip.wrap(label_element, id("editor-tab-tip")).into_any_element(),
            None => label_element.into_any_element(),
        }
    }

    /// Whether the tab's file is an `.analysisignore` or an `.editorconfig` with something to say about it. A comparison isn't a file
    /// of the project.
    fn noticed(&self, tab: &EditorTab, cx: &App) -> [bool; 2] {
        let is_file = tab.is_file();
        [is_file && analysis_ignore_banner::shows(&tab.path, cx), is_file && editor_config_banner::shows(&tab.path, &self.root)]
    }

    /// Whether a banner shows over the tab's file in the group `side`.
    fn has_banner(&self, tab: &EditorTab, side: usize, cx: &App) -> bool {
        self.noticed(tab, cx).contains(&true)
            || tab.is_file() && self.has_encoding_banner(tab, cx)
            || tab.editor_in(side).is_some_and(|editor| forced_wraps_banner::shows(editor, cx))
    }

    /// The banners over the tab's file in the group `side`.
    fn banners(&self, tab: &EditorTab, side: usize, cx: &Context<Self>) -> Vec<EditorNotificationPanel> {
        let encodings = if tab.is_file() { self.encoding_banners(tab, side, cx) } else { Vec::new() };
        self.notices(tab, tab.editor_in(side), side, cx).chain(encodings).collect()
    }

    /// The banners that don't tell of the text's problems (`EditorNotificationProvider`), over `editor` in the group `side`.
    fn notices(
        &self,
        tab: &EditorTab,
        editor: Option<&Entity<Editor>>,
        side: usize,
        cx: &App,
    ) -> impl Iterator<Item = EditorNotificationPanel> + use<> {
        let [ignores, no_config] = self.noticed(tab, cx);
        let wrapped = editor.filter(|editor| forced_wraps_banner::shows(editor, cx));
        let wraps = wrapped.map(|editor| forced_wraps_banner::banner(editor, side, cx));
        let ignores = ignores.then(|| analysis_ignore_banner::banner(side));
        let no_config = no_config.then(|| editor_config_banner::banner(self.root.clone(), side));
        let connection = connection_banner::banner(&tab.path.machine(), side, cx);
        connection.into_iter().chain(wraps).chain(ignores).chain(no_config)
    }

    /// Has the editors that are shown offer the first links of their banners among what can be done at the caret. (The problems'
    /// banners have their fixes there already, `FileLevelIntentionComponent.getIntentionAction`.)
    fn offer_banner_links(&self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_shown = std::iter::once(tab.side).chain(tab.mirrors.keys().copied()).any(|side| self.selected(side) == Some(index));
            if !matches!(tab.content, TabContent::Editor(_)) || !is_shown {
                continue;
            }
            for editor in self.editors_of(&tab.path) {
                let links = self.notices(tab, Some(&editor), 0, cx).filter_map(EditorNotificationPanel::first_action);
                let links = links.map(|(text, run)| ContextAction { is_notice: true, ..ContextAction::new(text, run) }).collect();
                editor.update(cx, |editor, cx| editor.set_notices(links, cx));
            }
        }
    }

    fn render_notice(&self, text: SharedString, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        div().size_full().flex().items_center().justify_center().text_color(editor::empty_text_foreground(theme)).child(text)
    }

    /// The hints painted on an empty editor area (`EditorEmptyTextPainter` with `UIUtil.TextPainter`):
    /// the label font at 16, lines `(height + leading) * 1.8` apart, the first baseline at 37.5% of
    /// the area's height, and the lines left-aligned in a block 10px wider on each side than the
    /// widest line, centered horizontally. Each line is an action and its shortcut, which follows
    /// the action text and a space (two in dark themes); dark themes draw the action text over a
    /// shadow one pixel right and down.
    fn render_empty(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let style = EmptyTextStyle {
            lines: empty_text_lines(self.project_view_visible, cx),
            family: theme.ui_font_family.clone(),
            text: editor::empty_text_foreground(theme),
            shortcut: editor::empty_text_shortcut_foreground(theme),
            shadow: theme.is_dark().then(|| gpui::hsla(0., 0., 0., 100. / 255.)),
        };
        canvas(|_, _, _| {}, move |bounds, _, window, cx| style.paint(bounds, window, cx)).size_full()
    }
}

impl EditorArea {
    /// Makes what a new group's tabs scroll with, whichever window draws first.
    fn prepare_groups(&mut self, cx: &mut Context<Self>) {
        let vertical = TabOptions::get(cx).vertical();
        for side in self.tabs.iter().flat_map(|t| std::iter::once(t.side).chain(t.mirrors.keys().copied())) {
            self.groups.panes.entry(side).or_default();
            let handle = self.groups.scroll.entry(side).or_default();
            if self.groups.bars.get(&side).is_none_or(|bar| bar.vertical() != vertical) {
                self.groups.bars.insert(side, jolt_ui::scrollbar::TabsScrollBar::new(handle, vertical, cx));
            }
        }
    }

    /// What the island around the editors fills for them.
    pub(crate) fn fills(&self) -> crate::island::IslandFills {
        self.groups.fills.clone()
    }
}

impl Render for EditorArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_pinned_first();
        self.follow_active_editor(cx);
        self.update_logs_in_front(cx);
        self.prepare_groups(cx);
        self.update_breadcrumbs(cx);
        self.check_encodings(cx);
        self.offer_banner_links(cx);
        for tab in &self.tabs {
            for (side, content) in std::iter::once((&tab.side, &tab.content)).chain(&tab.mirrors) {
                if let TabContent::Editor(editor) = content {
                    let has_bar = self.breadcrumbs_of(editor, cx).is_some_and(|(_, above)| above);
                    let room = breadcrumbs::room_above_find_bar(self.has_banner(tab, *side, cx) || has_bar, cx);
                    Editor::set_room_above_find_bar(editor, room, cx);
                }
            }
        }
        let zoom_indicator = self.render_zoom_indicator(window, cx);
        let window: &Window = window;
        let cx: &Context<Self> = cx;
        self.groups.main = Some(window.window_handle());
        let area = self.groups.area.clone();
        // The editor starts below the tab row (`JBTabsImpl.layoutComp`: the layout insets plus the
        // header height).
        // The marker popup over everything in the window, where the editor puts it.
        let line_status_popup = self.line_status_popup.as_ref().map(|host| {
            gpui::deferred(
                gpui::anchored().position(host.origin).position_mode(gpui::AnchoredPositionMode::Window).child(
                    // The old lines take no actions, and Escape closes the hint from them too.
                    div()
                        .cursor_default()
                        .on_key_down(cx.listener(|area, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                area.escape_line_status_popup(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(host.popup.clone()),
                ),
            )
            .with_priority(1)
        });
        div()
            .id("editor-area")
            .child(canvas(|_, _, _| {}, move |bounds, _, _, _| area.set(bounds)).absolute().size_full())
            .children(line_status_popup)
            .children(zoom_indicator)
            // `LineStatusMakerEscEditorHandler`: Escape in an editor closes the marker popup first.
            .capture_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                if action.id == "EditorEscape" {
                    this.escape_line_status_popup(window, cx);
                } else if this.perform_in_line_status_popup(&action.id, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .track_focus(&self.focus_handle)
            .when(self.active_diff().is_some(), |d| {
                d.on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape"
                        && let Some(index) = this.active_diff()
                    {
                        this.close_diff(index, window, cx);
                        cx.stop_propagation();
                    }
                }))
            })
            .on_action(cx.listener(Self::perform))
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_groups(window, cx))
            .children(self.context_menu.render(window))
            .child(tab_drag::listener(cx.weak_entity(), None))
    }
}

/// The lines of the empty editor area (`DefaultEditorEmptyTextProvider`): actions with their
/// shortcuts, Project View only while its tool window is hidden, then the drop hint.
fn empty_text_lines(project_view_visible: bool, cx: &App) -> Vec<(SharedString, SharedString)> {
    use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
    let text = |key: &str| ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default();
    // `getShortcutsText`: the double Shift first, then the shortcuts the keymap has.
    let mut everywhere = vec![SharedString::from(jolt_ui::keymap_text::double_shift_text())];
    everywhere.extend(ActionShortcuts::every("SearchEverywhere", cx));
    let mut lines = vec![(
        text("empty.text.search.everywhere"),
        SharedString::from(everywhere.join(&format!(" {} ", text("empty.text.shortcut.separator")))),
    )];
    let actions = [
        ("empty.text.project.view", "ActivateProjectToolWindow"),
        ("empty.text.go.to.file", "GotoFile"),
        ("empty.text.recent.files", "RecentFiles"),
        ("empty.text.navigation.bar", "ShowNavBar"),
    ];
    let shown = actions.into_iter().skip(if project_view_visible { 1 } else { 0 });
    // `appendAction`: none without a shortcut.
    lines.extend(shown.filter_map(|(key, id)| Some((text(key), ActionShortcuts::text(id, cx)?))));
    lines.push((text("empty.text.drop.files.to.open"), SharedString::default()));
    lines
}

/// `UIUtil.TextPainter`'s line spacing for the empty editor text.
const EMPTY_TEXT_LINE_SPACING: f32 = 1.8;

struct EmptyTextStyle {
    lines: Vec<(SharedString, SharedString)>,
    family: SharedString,
    text: Hsla,
    shortcut: Hsla,
    shadow: Option<Hsla>,
}

impl EmptyTextStyle {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let size = px(16.);
        // `paintEmptyText` sets the graphics up with `UISettings.setupAntialiasing`.
        let font = jolt_ui::fonts::painter_font(&self.family);
        let metrics = FontMetrics::new(&self.family, size, FontWeight::NORMAL, cx);
        let shape = |text: String, color: Hsla, window: &Window| {
            let run = TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text.into(), size, &[run], None)
        };
        // `FontMetrics.stringWidth` of each line without its shortcut tags.
        let java_width = |text: String, window: &Window| -> i32 {
            f32::from(jolt_ui::text_metrics::painter_string_width(&text, &font, size, window)) as i32
        };
        let line_text = |(action, shortcut): &(SharedString, SharedString)| {
            if shortcut.is_empty() { action.to_string() } else { format!("{action} {shortcut}") }
        };
        let max_width = self.lines.iter().map(|line| java_width(line_text(line), window)).max().unwrap_or(0);

        let width = f32::from(bounds.size.width) as i32;
        let height = f32::from(bounds.size.height) as i32;
        let x = (width - (max_width + 20)) / 2 + 10;
        let mut baseline = (height as f64 * 0.375) as i32;
        let line_height = metrics.line_height();
        for (action, shortcut) in &self.lines {
            // The text before the shortcut keeps the space that separates them.
            let text = if shortcut.is_empty() { action.to_string() } else { format!("{action} ") };
            let origin =
                |dx: i32, dy: i32| point(bounds.origin.x + px((x + dx) as f32), bounds.origin.y + metrics.top_for_baseline(baseline + dy));
            if let Some(shadow) = self.shadow {
                shape(text.clone(), shadow, window).paint(origin(1, 1), line_height, TextAlign::Left, None, window, cx).ok();
            }
            shape(text.clone(), self.text, window).paint(origin(0, 0), line_height, TextAlign::Left, None, window, cx).ok();
            if !shortcut.is_empty() {
                let extra = if self.shadow.is_some() { " " } else { "" };
                let offset = java_width(format!("{text}{extra}"), window);
                shape(shortcut.to_string(), self.shortcut, window)
                    .paint(origin(offset, 0), line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            // `yOffset += (height + leading) * lineSpacing`, an int plus a float truncated.
            baseline = (baseline as f32 + (metrics.height + metrics.leading) as f32 * EMPTY_TEXT_LINE_SPACING) as i32;
        }
    }
}

#[derive(Clone, Copy)]
enum TabKind {
    Strip { preview: bool, pinned: bool, dirty: bool },
    Drop,
}

/// Where the parts of an editor tab's label go.
#[derive(Clone)]
struct TabGeometry {
    kind: TabKind,
    label: LabelGeometry,
    /// As long as a line under the text is (`SimpleColoredComponent.drawTextAttributes`).
    line_width: f32,
}

impl std::ops::Deref for TabGeometry {
    type Target = LabelGeometry;

    fn deref(&self) -> &LabelGeometry {
        &self.label
    }
}

impl TabGeometry {
    fn layout(&self, given: Option<Pixels>, options: &TabOptions, state: LabelState) -> LabelLayout {
        let LabelState { pinned, hovered, .. } = state;
        let rules = LabelRules {
            single_row: options.single_row(),
            // A tab that isn't hovered keeps its parts where they go with enough room, cut off at its end.
            keeps_places: options.scrolls() && (!hovered || !options.vertical()) && !pinned && options.close == 0,
            button: if pinned || options.close != 2 { LabelGeometry::ICON_SIZE } else { px(0.) },
        };
        self.label.layout(given, rules, state)
    }

    /// With the content where a layout puts it.
    fn fitted(self, layout: &LabelLayout) -> Self {
        Self { label: self.label.fitted(layout), ..self }
    }

    /// With less around the parts.
    fn squeezed(self, insets: tab_rows::TabInsets) -> Self {
        Self { label: self.label.squeezed(insets), ..self }
    }

    fn preferred_height(insets: &gpui::Edges<Pixels>) -> Pixels {
        const UNSCALED_PREF_HEIGHT: Pixels = px(28.);
        UNSCALED_PREF_HEIGHT - insets.top - insets.bottom - editor_tabs::TOP_BORDER
    }

    fn new(name: &SharedString, kind: TabKind, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let font_size = editor_tabs::font_size(theme);
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
        let options = TabOptions::get(cx);
        let drop = matches!(kind, TabKind::Drop);
        // `editorTabLabelInsets`.
        let insets = if options.vertical() { editor_tabs::vertical_tab_insets(theme) } else { editor_tabs::tab_insets(theme) };
        // `EditorTabLabel.getPreferredHeight`, which tabs at a side keep; `JBTabsImpl.startDropOver` paints at it too,
        // before the strip layout stretches the label to the header height.
        let row_height = if drop || options.vertical() { Self::preferred_height(&insets) } else { editor_tabs::row_height(theme) };
        // `JBUI.CurrentTheme.EditorTabs.tabContentInsets`, by whether and where there is a button (`TabLabel.actionsPosition`,
        // `EditorTabLabel.isShowTabActions`).
        let (pinned, dirty) = match kind {
            TabKind::Strip { pinned, dirty, .. } => (pinned, dirty),
            TabKind::Drop => (false, false),
        };
        let actions = match options.close {
            _ if drop => ActionsPosition::None,
            2 if !pinned => ActionsPosition::None,
            1 => ActionsPosition::Left,
            _ => ActionsPosition::Right,
        };
        let content = match options.close {
            _ if drop => editor_tabs::no_action_insets(theme),
            2 if !pinned => editor_tabs::no_action_insets(theme),
            1 => editor_tabs::left_content_insets(theme),
            _ => editor_tabs::content_insets(theme),
        };
        let icon_size = LabelGeometry::ICON_SIZE;

        // `SimpleColoredComponent.computePreferredSize` rounds the icon, gap and text width up; the
        // text's width is the exact one, rounded up with them (all else is whole).
        let mut font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        if matches!(kind, TabKind::Strip { preview: true, .. }) {
            font.style = gpui::FontStyle::Italic;
        }
        let text_width = jolt_ui::text_metrics::java_text_width(name, &font, font_size, window);

        let trailing = if !drop && (options.close == 0 || (options.close == 2 && (pinned || dirty))) { icon_size } else { px(0.) };
        let parts = LabelParts {
            height: row_height,
            insets,
            content: (content.left, content.right),
            icon_gap: editor_tabs::ICON_TEXT_GAP,
            actions,
            trailing,
            text_width: px(text_width.ceil()),
            icon: options.icons.then(|| gpui::size(icon_size, icon_size)),
            icon_at_end: false,
        };
        Self { kind, label: LabelGeometry::new(parts, &metrics), line_width: text_width.floor() }
    }

    /// The icon of `file` and its name, with a `wave` under it or without.
    fn content(&self, name: SharedString, file: &'static str, text: Hsla, wave: Option<Hsla>, hover: Option<Hover>, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        // EditorTabLabel.paintDimmed also applies to the temporary TabInfo.
        // It is never hovered, even when GPUI paints it under the pointer.
        let dim = hover.is_some() || matches!(self.kind, TabKind::Drop);
        let color = if dim {
            jolt_ui::color_util::blend_colors_in_rgb(editor_tabs::background(theme), text, editor_tabs::unselected_blend(theme).into())
        } else {
            text
        };
        let name_in = |color: Hsla| {
            div()
                .absolute()
                .left(self.text_x)
                .top(self.text_top)
                .when(matches!(self.kind, TabKind::Strip { preview: true, .. }), |d| d.italic())
                .text_size(editor_tabs::font_size(theme))
                .line_height(self.text_line_height)
                .whitespace_nowrap()
                .text_color(color)
                .child(name.clone())
        };
        div()
            .absolute()
            .size_full()
            .when(TabOptions::get(cx).icons, |d| {
                let icon = div().absolute().left(self.icon_x).top(self.icon_y).w(self.icon_width).overflow_hidden().child(icon(file));
                let icon = icon.when(dim, |d| d.opacity(editor_tabs::unselected_alpha(theme)));
                d.child(icon.when_some(hover.clone(), |icon, hover| hover.style(icon, |s| s.opacity(1.))))
            })
            // Text takes its color at layout, which doesn't know what a turn of the wheel brings under the pointer: the name in
            // its color under the pointer is another one.
            .child(name_in(color).when_some(hover.clone(), |name, hover| hover.style(name, |s| s.invisible())))
            .children(hover.map(|hover| hover.style(name_in(text).invisible(), |s| s.visible())))
            .children(wave.map(|color| {
                let font_size = editor_tabs::font_size(theme);
                let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
                // `TabLabel`'s component starts with the icon.
                let start = f32::from(self.text_x - self.icon_x);
                let font = (&theme.ui_font_family, font_size, FontWeight::NORMAL);
                let wave = jolt_ui::colored_text::wave(color, start, self.line_width, font, cx);
                wave.left(self.text_x).top(self.text_top + px(metrics.ascent as f32))
            }))
    }
}

/// `EditorTabPresentationUtil.getFileForegroundColor`: the color of the status of a tab's file, if it is changed.
fn status_color(tab: &EditorTab, cx: &App) -> Option<Hsla> {
    FileStatuses::color(&tab.path, cx)
}

/// `FileEditorManager.isChanged`: neither unchanged in version control nor unversioned.
fn is_changed(path: &MachinePath, cx: &App) -> bool {
    FileStatuses::is_changed(path, cx)
}

/// `EditorWindow.getTabClosingOrder`: when to close a tab that is the `visited`th of the last visited ones, the lowest first. Those
/// not visited lately come first, then those that `goes_early`, then the others, the least recently visited first.
fn closing_rank(visited: Option<usize>, goes_early: bool) -> (u8, std::cmp::Reverse<usize>) {
    let part = match visited {
        None => 0,
        Some(_) if goes_early => 1,
        Some(_) => 2,
    };
    (part, std::cmp::Reverse(visited.unwrap_or_default()))
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    fn open(tabs: &mut Vec<EditorTab>, active: Option<usize>, path: &str, preview: bool) -> usize {
        EditorTab::open(tabs, 0, active, path.into(), preview, |_| TabContent::Notice("fixture".into()))
    }

    #[test]
    fn each_group_replaces_only_its_own_preview() {
        let mut tabs = vec![];
        for (side, name) in [(0, "left"), (2, "right"), (2, "replacement")] {
            EditorTab::open(&mut tabs, side, None, name.into(), true, |_| TabContent::Notice("fixture".into()));
        }
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].path, MachinePath::new("left"));
        assert_eq!(tabs[1].path, MachinePath::new("replacement"));
        assert!(tabs[0].preview && tabs[1].preview);
    }

    #[test]
    fn preview_reuses_its_slot_even_when_another_tab_is_selected() {
        let mut tabs = vec![];
        open(&mut tabs, None, "a", false);
        open(&mut tabs, Some(0), "c", false);
        assert_eq!(open(&mut tabs, Some(0), "b", true), 1);
        assert_eq!(open(&mut tabs, Some(2), "d", true), 1);
        assert_eq!(tabs.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(), ["a", "d", "c"]);
        assert!(tabs[1].preview);
    }

    #[test]
    fn explicit_open_keeps_the_editor_and_preview_never_demotes_it() {
        let mut tabs = vec![];
        open(&mut tabs, None, "a", true);
        for preview in [false, true] {
            assert_eq!(EditorTab::open(&mut tabs, 0, Some(0), "a".into(), preview, |_| panic!("reloaded existing editor")), 0);
            assert!(!tabs[0].preview);
        }
        assert_eq!(open(&mut tabs, Some(0), "b", true), 1);
        assert_eq!(tabs.len(), 2);
    }

    #[test]
    fn new_regular_tab_retires_preview_and_accounts_for_removed_index() {
        let mut tabs = vec![];
        open(&mut tabs, None, "a", false);
        open(&mut tabs, Some(0), "b", true);
        assert_eq!(open(&mut tabs, Some(1), "c", false), 1);
        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().all(|tab| !tab.preview));
    }
}

impl EditorArea {
    /// The Find in Files popup's window, while it is open.
    pub(crate) fn find_window(&self) -> Option<gpui::AnyWindowHandle> {
        self.find_files.as_ref().map(|(_, handle)| *handle)
    }

    /// Closes the Find in Files popup with what it is set to kept, as the project closes.
    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((popup, handle)) = self.find_files.take() {
            popup.update(cx, |popup, cx| popup.save_settings(&mut self.find_model, cx));
            crate::find_files::close(&self.root, handle, window, cx);
        }
    }

    /// Shows the popup, searching in the folder of `context`, the file or folder it is asked for on
    /// outside an editor (`FindInProjectUtil.setDirectoryName`), or in the project.
    pub(crate) fn find_in(&mut self, context: Option<MachinePathBuf>, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let directory = context.and_then(|path| crate::files::folder_of(&path, cx));
        let current = self.active.and_then(|index| self.tabs.get(index)).filter(|tab| matches!(tab.content, TabContent::Editor(_)));
        let mut model = self.find_model.clone();
        let text = current.and_then(|tab| match &tab.content {
            TabContent::Editor(editor) => editor.read(cx).text_to_find(directory.is_none(), model.options.regex, cx),
            _ => None,
        });
        if let Some(directory) = &directory {
            model.set_directory(directory);
        }
        if let Some((query, replacement)) = text {
            model.set_text(query, replacement.filter(|_| replace));
        }
        self.show_find(model, replace, window, cx);
    }

    /// The popup for a search that was shown in the Find tool window (`StringUsageTarget.showSettings`).
    pub(crate) fn find_again(&mut self, request: &crate::find_files::FindRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.show_find(request.model.clone(), request.replace, window, cx);
    }

    /// What Search Everywhere searches, the search in files' model it shares, and the text it starts
    /// with (`GotoActionBase.getInitialText`: a selection within a line).
    pub(crate) fn search_everywhere(&self, cx: &App) -> (SearchSource, crate::find_files::FindModel, Option<String>) {
        let editors = self.tabs.iter().filter(|tab| tab.is_file() && matches!(tab.content, TabContent::Editor(_)));
        let open = editors.map(|tab| tab.path.clone()).collect();
        let current = self.active.and_then(|index| self.tabs.get(index)).filter(|tab| matches!(tab.content, TabContent::Editor(_)));
        let selection = current.and_then(|tab| match &tab.content {
            TabContent::Editor(editor) => editor.read(cx).selected_text(),
            _ => None,
        });
        let initial = selection.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty() && !text.contains('\n'));
        let current = current.filter(|tab| tab.is_file()).map(|tab| tab.path.as_path());
        let recent: Vec<_> = self.history.files().cloned().collect();
        let source = SearchSource::new(self.root.clone(), open, self.buffers(cx), &recent, current, self.has_repository(cx));
        (source, self.find_model.clone(), initial)
    }

    /// The search in files that was made last (`FindManager.getFindInProjectModel`).
    pub(crate) fn set_find_model(&mut self, model: crate::find_files::FindModel) {
        self.find_model = model;
    }

    pub(crate) fn take_find_options(&mut self, model: &crate::find_files::FindModel) {
        self.find_model.take_options(model);
    }

    /// Find in Files for `query`.
    pub(crate) fn find_text(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut model = self.find_model.clone();
        model.set_text(query, None);
        self.show_find(model, false, window, cx);
    }

    fn show_find(&mut self, model: crate::find_files::FindModel, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        use crate::find_files::{FindEvent, FindFiles};

        let (open, buffers, has_repository) = (self.open_text_files(cx), self.buffers(cx), self.has_repository(cx));
        let area = cx.weak_entity();
        let current = self.active.and_then(|index| self.tabs.get(index)).filter(|tab| matches!(tab.content, TabContent::Editor(_)));
        let current = current.filter(|tab| tab.is_file());
        let viewed = (self.history.files().cloned().collect(), current.map(|tab| tab.path.clone()));
        // `showUI`: a popup that shows already (it is pinned) takes the search.
        if let Some((popup, _)) = &self.find_files {
            popup.update(cx, |popup, cx| popup.init_by_model(&model, replace, cx));
            return;
        }
        let popup = cx.new(|cx| FindFiles::new(self.root.clone(), model, open, buffers, area, viewed, has_repository, replace, window, cx));
        cx.subscribe_in(&popup, window, |this, popup, event, window, cx| {
            if let FindEvent::Mode(replace) = event {
                popup.update(cx, |popup, cx| {
                    popup.save_settings(&mut this.find_model, cx);
                    popup.init_by_model(&this.find_model, *replace, cx);
                });
                return;
            }
            // Replace leaves the popup open; everything else closes it.
            let stays = matches!(event, FindEvent::Replace(_, false));
            if !stays && let Some((popup, handle)) = this.find_files.take() {
                popup.update(cx, |popup, cx| popup.save_settings(&mut this.find_model, cx));
                // Deferred: the popup's window may be handling the event that closes it.
                let root = this.root.clone();
                window.defer(cx, move |window, cx| crate::find_files::close(&root, handle, window, cx));
            }
            match event {
                FindEvent::Replace(changes, closes) => {
                    this.replace_in_files(changes.clone(), window, cx);
                    if *closes {
                        this.focus_active(window, cx);
                    }
                }
                FindEvent::Mode(_) => {}
                FindEvent::ShowUsages(request) => {
                    // The editor has the focus until the Find tool window takes it.
                    this.focus_active(window, cx);
                    cx.emit(EditorAreaEvent::ShowUsages(crate::usage_view::UsageSearch::Find(request.clone())));
                }
                FindEvent::Close => this.focus_active(window, cx),
                // `navigateToSelectedUsage`: the first usage navigated to, the others highlighted in
                // their editors in turn (`highlightInEditor`), each instead of the one before.
                FindEvent::Open(usages) => {
                    this.remember(cx);
                    let mut highlighted: Option<Entity<jolt_editor::Editor>> = None;
                    for (index, (path, start, end)) in usages.iter().enumerate() {
                        this.open(path.clone(), window, cx);
                        let Some(TabContent::Editor(editor)) = this.active.map(|i| &this.tabs[i].content) else { continue };
                        let editor = editor.clone();
                        if let Some(before) = highlighted.take() {
                            before.update(cx, |editor, cx| editor.release_segment(cx));
                        }
                        if index == 0 {
                            // `OpenFileDescriptor`: the caret at the usage, nothing selected.
                            editor.update(cx, |editor, cx| editor.move_caret_and_center(*start, cx));
                        } else {
                            editor.update(cx, |editor, cx| editor.highlight_segment(*start, *end, window, cx));
                            highlighted = Some(editor);
                        }
                    }
                }
            }
            cx.notify();
        })
        .detach();
        let task = crate::find_files::show(popup.clone(), window, cx);
        cx.spawn(async move |this, cx| {
            if let Some(handle) = task.await {
                this.update(cx, |this, _| this.find_files = Some((popup, handle))).ok();
            }
        })
        .detach();
        cx.notify();
    }
}
