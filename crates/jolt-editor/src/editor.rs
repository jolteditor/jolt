// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt (getComponentImage)
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SelectWordHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/UnSelectWordHandler.java
// - platform/lang-impl/src/com/intellij/find/FindUtil.java (configureFindModel, selectSearchResultsInEditor)
// - platform/lang-impl/src/com/intellij/find/EditorSearchSession.java (the selection to restore)
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/SearchResults.java
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/SelectionManager.java
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/LivePreview.java
// - platform/lang-impl/src/com/intellij/find/impl/livePreview/EditorLivePreviewPresentation.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleColumnModeAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PositionPanel.kt
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (guessBestPopupLocation)
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/CaretData.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorPainter.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/indentGuide/IndentGuideRenderer.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/indentGuide/IndentGuides.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorMarkupModelImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorCaretPainter.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorView.java (caret metrics)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (line numbers, separator)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCopyPastProvider.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (mouse press, popup and getDefaultCursor)
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (isCaretInsideSelection)

//! A text editor: the gutter with line numbers, then the text, painted for the visible lines only
//! so the cost does not grow with the file.

pub(crate) mod annotations;
mod asking;
mod backdrops;
mod braces;
mod breadcrumbs;
mod calls;
mod caret_animation;
mod caret_moves;
pub(crate) mod caret_state;
mod carets;
pub(crate) mod code_lens;
pub(crate) mod color_sample;
pub(crate) mod commands;
pub(crate) mod completion;
pub mod console;
pub(crate) mod context_actions;
mod declarations;
pub(crate) mod decorations;
mod deleting;
pub(crate) mod diagnostics;
mod drag_text;
mod each_caret;
pub(crate) mod excerpt;
mod expand_word;
pub(crate) mod find_next;
pub(crate) mod folding;
pub(crate) mod following;
pub(crate) mod font_sample;
pub(crate) mod font_size;
pub(crate) mod fragment;
mod fragment_hint;
mod glide;
mod go_to_line;
pub(crate) mod gutter_icons;
mod gutter_mouse;
pub(crate) mod hard_wrap;
pub(crate) mod highlighting;
pub(crate) mod hover_popup;
mod indent_guides;
pub(crate) mod inlay_hints;
pub(crate) mod inspection_popup;
mod light_bulb;
mod line_ends;
pub mod line_gaps;
mod line_widths;
pub(crate) mod links;
pub(crate) mod live_templates;
pub(crate) mod markdown_toolbar;
mod mouse_carets;
mod named_regions;
pub(crate) mod navigation;
pub(crate) mod occurrences;
pub(crate) mod offered_commands;
mod on_save;
mod overwriting;
pub(crate) mod parameter_info;
mod paste_text;
pub(crate) mod path_suggestions;
pub(crate) mod postfix;
mod projection;
#[cfg(test)]
mod random_input;
pub(crate) mod renaming;
mod scrolling;
mod selected_changes;
pub mod selection_toolbar;
pub(crate) mod semantic;
mod separators;
mod smart_typing;
pub(crate) mod snippet;
mod sticky_lines;
mod sticky_selection;
mod stripe_hover;
mod surrounding;
mod tag_names;
mod tag_tree;
pub(crate) use tag_tree::tag_crumb_colors;
mod text_actions;
pub(crate) mod unchanged_folds;
mod undoing;
mod unwrapping;
mod usage_example;
pub mod view_state;
mod whitespaces;
mod word_completion;
pub(crate) mod writing;
use caret_state::CaretState;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, FocusHandle, Focusable, Font, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollEvent, ShapedLine, SharedString, Styled,
    TextAlign, TextRun, Window, canvas, div, fill, point, px, size,
};
use gpui::{ElementInputHandler, EntityInputHandler, StatefulInteractiveElement as _, UTF16Selection, prelude::FluentBuilder as _};
use jolt_ui::advanced_settings::{DISTRACTION_FREE_MARGIN, LINE_NUMBER_FONT_SIZE_DELTA};
use jolt_ui::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use jolt_ui::words::{CaretStop, CharClass, char_class};
use jolt_ui::{ActiveTheme, FontMetrics, PerformAction, Theme, hsla};

use crate::annotation::{AnnotatedLine, GutterAnnotation, ShownAnnotation};
use crate::gutter::Annotations;

use crate::char_widths::next_tab_stop;
use crate::document::Document;
use crate::error_stripe::{self, ErrorStripe};
use crate::gutter::{GutterLayout, string_width};
use crate::letter_spacing::{self, Spacers};
use crate::metrics::{EditorMetrics, Spacing};
use crate::replacement::ReplacementPreview;
use crate::search::{MATCHES_LIMIT, Search, SearchOptions, first_from};
use crate::special_characters::{self, Brackets};
use indent_guides::indent_guides;
use inlay_hints::{Gap, Gaps};
use jolt_ui::balloon::Position as HintPosition;
use jolt_ui::editor_hint::EditorHint;
use jolt_ui::label_balloon::LabelBalloons;

use crate::background_styles::{BackgroundLayer, BackgroundStyles};
use crate::search_bar::{FindSettings, SearchBar, SearchBarEvent};
use crate::selection_outline::{Row, Segment, corner_radius, rounded, shapes, snap};
use crate::settings::EditorSettings;

/// `CodeStyleDefaults.DEFAULT_TAB_SIZE`.
pub(crate) const TAB_SIZE: usize = 4;
/// `CodeStyleSettings.RIGHT_MARGIN`.
pub(crate) const RIGHT_MARGIN: usize = 120;
/// The `editor.caret.width` registry value.
const CARET_WIDTH: f32 = 2.;
/// The text's inset on the left when the vertical bar is there: the bar's width
/// (`JBViewport.ViewBorder.addViewInsets`, an overlapping bar that isn't opaque).
fn mirrored_text_inset(cx: &App) -> Pixels {
    error_stripe::width(cx)
}
/// `ToggleAreaThumbRenderer.getDrawArea`.
const AREA_BAR_WIDTH: f32 = 3.;
/// `editor.virtual.lines`: empty lines the editor can scroll past the end (`getAdditionalLinesCount`).
const VIRTUAL_LINES: f32 = 5.;
/// `EditorSettingsState.myAdditionalColumnsCount`: columns it can scroll past the widest line.
const ADDITIONAL_COLUMNS: f32 = 3.;
/// The inspection widget's panel above the error stripe (`EditorMarkupModelImpl.statusPanel`):
/// the toolbar's 2px border around a traffic light button whose 2px insets hold the 18px
/// `statusIconSize` label.
const STATUS_PANEL_SIZE: Pixels = px(26.);
/// The status panel without the inspection widget's toolbar (`showToolbar` off, as in a diff
/// editor): the 16 pixel `smallIconLabel`, the panel kept `statusIconSize` high.
const SMALL_STATUS_ICON: Pixels = px(16.);
const STATUS_ICON_SIZE: Pixels = px(18.);
const STATUS_TOOLBAR_BORDER: Pixels = px(2.);
const STATUS_BUTTON_INSETS: Pixels = px(2.);
/// Lines longer than this are shaped only where they are visible, treating each character as
/// one column; a minified file's single line can be megabytes long.
const LONG_LINE: usize = 4096;

/// The IntelliJ editor actions the editor implements; the keymap binds their shortcuts in the
/// "Editor" key context.
pub const ACTIONS: &[&str] = &[
    "EditorCloneCaretAbove",
    "EditorCloneCaretBelow",
    "FindWordAtCaret",
    "FindPrevWordAtCaret",
    "SelectNextOccurrence",
    "SelectAllOccurrences",
    "UnselectPreviousOccurrence",
    "PasteMultiple",
    "GotoLine",
    "GotoCustomRegion",
    "GotoNextError",
    "GotoNextElementUnderCaretUsage",
    "GotoPrevElementUnderCaretUsage",
    "HighlightUsagesInFile",
    "FindUsagesInFile",
    "GotoPreviousError",
    "ShowErrorDescription",
    "MethodDown",
    "MethodUp",
    "VcsShowNextChangeMarker",
    "VcsShowPrevChangeMarker",
    "VcsShowCurrentChangeMarker",
    "Vcs.RollbackChangedLines",
    "Vcs.ShowDiffChangedLines",
    "EditorToggleShowWhitespaces",
    "EditorToggleShowLineNumbers",
    "EditorToggleShowGutterIcons",
    "EditorToggleShowIndentLines",
    "MoveLineUp",
    "MoveLineDown",
    "MoveStatementUp",
    "MoveStatementDown",
    "MoveElementLeft",
    "MoveElementRight",
    "EditorCompleteStatement",
    "AutoIndentLines",
    "EditorMatchBrace",
    "EditorCodeBlockStart",
    "EditorCodeBlockEnd",
    "EditorCodeBlockStartWithSelection",
    "EditorCodeBlockEndWithSelection",
    "EditorJoinLines",
    "CommentByLineComment",
    "CommentByBlockComment",
    "EditorSplitLine",
    "EditorIndentSelection",
    "EditorUnindentSelection",
    "EditorIndentLineOrSelection",
    "EditorLeft",
    "EditorRight",
    "EditorUp",
    "EditorDown",
    "EditorLeftWithSelection",
    "EditorRightWithSelection",
    "EditorUpWithSelection",
    "EditorDownWithSelection",
    "EditorLineStart",
    "EditorLineEnd",
    "EditorLineStartWithSelection",
    "EditorLineEndWithSelection",
    "EditorTextStart",
    "EditorTextEnd",
    "EditorTextStartWithSelection",
    "EditorTextEndWithSelection",
    "EditorPageUp",
    "EditorPageDown",
    "EditorPageUpWithSelection",
    "EditorPageDownWithSelection",
    "EditorSelectWord",
    "EditorUnSelectWord",
    "EditorPreviousWord",
    "EditorNextWord",
    "EditorPreviousWordWithSelection",
    "EditorNextWordWithSelection",
    "EditorPreviousWordInDifferentHumpsMode",
    "EditorNextWordInDifferentHumpsMode",
    "EditorPreviousWordInDifferentHumpsModeWithSelection",
    "EditorNextWordInDifferentHumpsModeWithSelection",
    "EditorDeleteToWordStartInDifferentHumpsMode",
    "EditorDeleteToWordEndInDifferentHumpsMode",
    "$SelectAll",
    "$Copy",
    "$Cut",
    "$Paste",
    "$Undo",
    "$Redo",
    "EditorEscape",
    "EditorBackSpace",
    "EditorDelete",
    "EditorEnter",
    "EditorStartNewLine",
    "EditorTab",
    "EditorDeleteToWordStart",
    "EditorDeleteToWordEnd",
    "EditorDeleteLine",
    "EditorToggleUseSoftWraps",
    "EditorContextInfo",
    "CollapseSelection",
    "CollapseBlock",
    "ExpandRegion",
    "CollapseRegion",
    "ExpandRegionRecursively",
    "CollapseRegionRecursively",
    "ExpandToLevel1",
    "ExpandToLevel2",
    "ExpandToLevel3",
    "ExpandToLevel4",
    "ExpandToLevel5",
    "ExpandAllToLevel1",
    "ExpandAllToLevel2",
    "ExpandAllToLevel3",
    "ExpandAllToLevel4",
    "ExpandAllToLevel5",
    "ExpandDocComments",
    "CollapseDocComments",
    "ExpandAllRegions",
    "CollapseAllRegions",
    "ExpandCollapseToggleAction",
    "EditorToggleColumnMode",
    "EditorToggleInsertState",
    "EditorToggleStickySelection",
    "ShowIntentionActions",
    "GotoDeclaration",
    "GotoDeclarationOnly",
    "GotoTypeDeclaration",
    "GotoImplementation",
    "GotoRelated",
    "ReformatCode",
    "ShowReformatFileDialog",
    "OptimizeImports",
    "RenameElement",
    "IntroduceVariable",
    "IntroduceConstant",
    "IntroduceField",
    "ExtractMethod",
    "Inline",
    "FindUsages",
    "ShowSettingsAndFindUsages",
    "ShowUsages",
    "CodeCompletion",
    "SmartTypeCompletion",
    "InsertLiveTemplate",
    "ExpandLiveTemplateByTab",
    "ExpandLiveTemplateCustom",
    "NextTemplateVariable",
    "PreviousTemplateVariable",
    "HippieCompletion",
    "HippieBackwardCompletion",
    "ParameterInfo",
    "EditorLookupUp",
    "EditorLookupDown",
    "Generate",
    "ReplaceInPath",
    "FindInPath",
    "EditorDuplicate",
    "EditorToggleCase",
    "EditorSortLines",
    "EditorReverseLines",
    "EditorUniqueLines",
    "EditorDuplicateLines",
    "EditorTranspose",
    "EditorStartNewLineBefore",
    "EditorCutLineEnd",
    "EditorCutLineBackward",
    "EditorDeleteToLineStart",
    "EditorDeleteToLineEnd",
    "EditorKillToWordStart",
    "EditorKillToWordEnd",
    "EditorKillRegion",
    "EditorKillRingSave",
    "EditorHungryBackSpace",
    "ConvertIndentsToSpaces",
    "ConvertIndentsToTabs",
    "FillParagraph",
    "EditorSelectLine",
    "EditorAddCaretPerSelectedLine",
    "EditorSelectSingleLineAtCaret",
    "EditorSwapSelectionBoundaries",
    "EditorForwardParagraph",
    "EditorBackwardParagraph",
    "EditorForwardParagraphWithSelection",
    "EditorBackwardParagraphWithSelection",
    "EditorMoveToPageTop",
    "EditorMoveToPageBottom",
    "EditorMoveToPageTopWithSelection",
    "EditorMoveToPageBottomWithSelection",
    "EditorMoveUpAndScroll",
    "EditorMoveDownAndScroll",
    "EditorMoveUpAndScrollWithSelection",
    "EditorMoveDownAndScrollWithSelection",
    "EditorScrollToCenter",
    "EditorScrollTop",
    "EditorScrollBottom",
    "EditorScrollUp",
    "EditorScrollDown",
    "EditorScrollLeft",
    "EditorScrollRight",
    "EditorIncreaseFontSize",
    "EditorDecreaseFontSize",
    "EditorIncreaseFontSizeGlobal",
    "EditorDecreaseFontSizeGlobal",
    "EditorResetFontSize",
    "EditorResetFontSizeGlobal",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    /// A character index into the line.
    pub column: usize,
}

/// The parts of the focused editor's state used by Edit menu presentations. A caret
/// blink or a move within a selection must not rebuild the native menu bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditMenuState {
    /// Whether it is a side of a comparison, and not a file's own editor.
    pub in_comparison: bool,
    /// Whether there is a change after the caret and one before it, in a file whose changes are known.
    pub changes: Option<(bool, bool)>,
    /// Whether the caret or the selection is at a change (`LineStatusActionBase.isSomeChangeSelected`).
    pub change_selected: bool,
    pub decorations: decorations::Decorations,
    /// Whether it has breadcrumbs, if it can have them. The editor's owner knows.
    pub breadcrumbs: Option<bool>,
    pub soft_wraps: bool,
    pub can_fold: bool,
    pub column_mode: bool,
    pub selection: bool,
    /// Whether copies have their colors anyway.
    pub rich_copy: bool,
    pub undo: bool,
    pub redo: bool,
    pub multiple_lines: bool,
    /// Fill Paragraph knows the language: only plain text.
    pub can_fill: bool,
    /// Whether there is an element to move among others.
    pub can_move_element: bool,
    /// Whether lines can be indented by what they are in, and blocks of code folded.
    pub can_auto_indent: bool,
    pub can_surround: bool,
    pub can_insert_template: bool,
    pub can_fold_blocks: bool,
    pub can_unwrap: bool,
    /// Whether each of the Markdown plugin's actions is enabled and on. All count as enabled where only the kind of the file was looked at.
    pub markdown: Option<[(bool, bool); markdown_toolbar::ACTIONS.len()]>,
    /// Whether there are comments for lines, and for selections.
    pub comments: (bool, bool),
    pub refactorings: renaming::Refactorings,
    /// Whether it is known what the file declares.
    pub structure: bool,
    /// Whether there is a hierarchy of calls, and of types.
    pub hierarchies: (bool, bool),
    /// Whether there is anyone to ask for documentation.
    pub documentation: bool,
    pub in_search_field: bool,
    /// Whether there is a problem at the caret (`ShowErrorDescriptionHandler.findInfoUnderCaret`).
    pub problem: bool,
    /// Whether there is anyone to ask what a call takes.
    pub parameters: bool,
}

/// What an editor tells its owner.
pub enum EditorEvent {
    /// The caret was led to another line, away from `from`, where Back returns.
    Navigated { from: crate::ViewState },
    /// Text has changed, including via undo or redo.
    DocumentChanged(crate::DocumentChange),
    /// A right click in the gutter at a window position, on a line: its popup menu
    /// (`EditorGutterComponentImpl.invokePopup` with `IdeActions.GROUP_EDITOR_GUTTER`).
    /// Over a bookmark's icon it is that icon's (`getPopupMenuActions`).
    GutterPopup { position: Point<Pixels>, line: usize, bookmark: bool },
    /// A right click on the annotations of a provider, on a line it annotates or on none.
    AnnotationPopup { position: Point<Pixels>, line: AnnotatedLine },
    /// A click on a bookmark's icon in the gutter.
    BookmarkClicked { line: usize, click: gutter_icons::BookmarkClick },
    /// The editor content's popup, separate from the gutter (EditorImpl.invokePopupIfNeeded).
    ContentPopup { position: Point<Pixels> },
    /// The menu of the sticky lines (`EditorStickyLinesSettings`).
    StickyLinesPopup { position: Point<Pixels> },
    /// A click on a VCS marker (`LineStatusMarkerRendererWithPopupController.doAction`): the
    /// range, and where its popup shows in window coordinates, as wide as the text area there; or
    /// after the caret has gone to the range.
    LineStatusPopup { range: crate::line_status::LineStatusRange, anchor: Option<Point<Pixels>> },
    /// A mouse button went down in the editor (`EditorMouseListener.mousePressed`), before
    /// anything it does.
    MousePressed,
    /// Text dragged over the editor gave it the focus.
    DragFocused,
    /// The find bar's search, for the Find tool window (`FindUtil.findAllAndShow`).
    FindAll(String, crate::search::SearchOptions),
    /// A page of the Settings dialog, by its id.
    OpenSettings(&'static str),
    /// One of the values suggested ([`FieldValues`]) was chosen, by its index among them.
    ValueChosen(usize),
    /// A live template is to be edited in its settings.
    EditLiveTemplate(std::rc::Rc<crate::live_templates::LiveTemplate>),
    /// A postfix template of a group of languages is to be edited in its settings.
    EditPostfixTemplate(&'static str, std::rc::Rc<crate::postfix::Form>),
    /// One of several expressions is to be chosen for a postfix template.
    ChooseExpression(postfix::Expressions),
    /// A command is selected in the list of suggestions: what tells it from others, what to show for it and where the list is.
    PreviewCommand(Option<(SharedString, Option<offered_commands::CommandPreview>, Bounds<Pixels>)>),
    /// The key that shows or hides that.
    ToggleCommandPreview,
    /// This editor's font has another size (`PROP_FONT_SIZE`), as whole points.
    FontSizeChanged,
    /// The scheme's font has another size.
    FontSizeOfAllChanged,
    /// The choice of [`EditorSettings::code_lens`].
    ShowCodeLens(bool),
    /// Not to show what language servers tell above lines, or anything there ([`crate::GeneralSettings::code_vision`]).
    HideCodeLenses { all: bool },
    /// A click on the inspection widget (`UIController.toggleProblemsView`).
    ToggleProblems,
    /// The caret went to the next or previous problem.
    WentToProblem(diagnostics::Diagnostic),
    /// Undo or Redo at an edit that is a part of a change of several files.
    UndoCommand { id: u64, redo: bool },
    /// Parts of this document are to be replaced while the editor of another is in use, as one step to undo in both.
    ReplaceBeside { beside: gpui::WeakEntity<Editor>, name: Option<SharedString>, edits: Vec<(std::ops::Range<usize>, String)> },
    /// The document changed in another editor of the file.
    DocumentFollowed,
    /// The steps to undo or redo are others, the text being the same.
    HistoryChanged,
    /// The mouse is over a folded part without changes now, or over none ([`Editor::set_unchanged_folds`]).
    OverUnchanged(Option<usize>),
    /// A click on one.
    UnchangedClicked(usize),
    /// A line's number was clicked in a way that goes to declarations, in a comparison.
    LineNumberClicked(usize),
}

impl gpui::EventEmitter<EditorEvent> for Editor {}

/// `HighlighterLayer.LAST + 1`, over the selection's layer.
const SEGMENT_LAYER: i32 = 6001;

/// What an editor is for (`EditorKind`), as far as it changes how it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    /// A file's editor (`MAIN_EDITOR`, one `EditorUtil.isRealFileEditor` holds for).
    MainEditor,
    /// A side of a comparison (`DIFF`).
    Diff,
    /// A usage preview (`PREVIEW`), set up as `UsagePreviewPanel.customizeEditorSettings` sets
    /// it: no folding outline, no lines or columns to scroll past the text.
    Preview,
    /// A declaration in a popup (`ImplementationViewComponent.tuneEditor`).
    Definition,
    /// A live template's text (`TemplateEditorUtil.createEditor`): no gutter, caret row or indent guides.
    Template,
    /// Code that shows what something in the settings does (`ActionUsagePanel.createEditor`).
    Example,
    /// A text to look at, with nothing beside it (`ContentChooser.createIdeaEditor`): no gutter or indent guides.
    Viewer,
    /// A sample of a color scheme (`FontEditorPreview.createPreviewEditor`): an empty gutter, spaces shown, no indent guides.
    Sample,
    /// A sample of the gutter's change markers and annotations (`VcsPreviewPanel`).
    ChangesSample,
    /// The output of programs (`ConsoleViewUtil.setupConsoleEditor`): the folding outline alone beside it, and none of the
    /// marks that code has.
    Console,
}

impl EditorKind {
    /// `EditorMarkupModelImpl.isErrorStripeVisible`: set by a file's editor
    /// (`ErrorStripeEditorCustomization`) and a diff's (`DiffUtil`), not by a preview, whose
    /// scroll bar is a plain one with no marks and no inspection widget above it.
    fn error_stripe_visible(self) -> bool {
        use EditorKind::{ChangesSample, Console, Definition, Example, Preview, Template, Viewer};
        !matches!(self, Preview | Definition | Template | Example | Viewer | ChangesSample | Console)
    }

    /// `EditorSettings.getAdditionalLinesCount` and `getAdditionalColumnsCount`.
    fn additional(self) -> (f32, f32) {
        match self {
            EditorKind::Preview | EditorKind::Example | EditorKind::Sample | EditorKind::Console => (0., 0.),
            EditorKind::Definition => (1., 1.),
            _ => (VIRTUAL_LINES, ADDITIONAL_COLUMNS),
        }
    }
}

/// What a hint points at.
#[derive(Clone, Copy)]
enum HintPlace {
    /// The character at an offset.
    Character(usize),
    /// `x` in the text's width, in the line with the character at `offset`.
    InLine { offset: usize, x: f32 },
    /// A place in the text, which is a line's top for a hint below that line.
    Point(f32, f32),
    /// A place in the editor, from its top left, whatever shows there.
    View(Point<Pixels>),
}

/// The hint showing.
struct ShownHint {
    hint: EditorHint,
    place: HintPlace,
    /// Hides it on a key.
    _keys: gpui::Subscription,
}

/// Where the caret goes in an editor that is still to get its size.
#[derive(Clone, Copy)]
enum FirstScroll {
    /// `scrollToCaret(ScrollType.CENTER)`.
    Center,
    Top,
    /// `scrollToCaret(ScrollType.RELATIVE)`.
    Relative,
    /// The end of a console.
    End,
}

pub struct Editor {
    whole_occurrence: bool,
    wrap_occurrence: bool,
    layout: projection::Layout,
    secondary: Vec<Span>,
    column_mode: bool,
    hint: Option<ShownHint>,
    /// The key pressed now has hidden a hint.
    hint_hidden: bool,
    balloons: LabelBalloons<Self>,
    hover: hover_popup::HoverPopups,
    inspection: inspection_popup::InspectionPopup,
    selection_toolbar: selection_toolbar::SelectionToolbar,
    /// Which problems the text shows, and who keeps that.
    level: inspection_popup::HighlightLevel,
    level_handler: Option<(SharedString, inspection_popup::LevelHandler)>,
    stripe_hover: stripe_hover::StripeHover,
    light_bulb: light_bulb::LightBulb,
    completion: completion::Completion,
    parameters: parameter_info::ParameterHint,
    occurrences: occurrences::Occurrences,
    tab_outs: Vec<smart_typing::TabOut>,
    grouped: Option<deleting::Grouped>,
    /// The names of an element's tags that are edited together.
    tag_names: Option<tag_names::TagNames>,
    /// The carets between quotes that `=` brought, as offsets, until something else is typed.
    quoted_at: Vec<usize>,
    /// Where a blank came with a colon.
    spaced_at: Vec<usize>,
    /// Where Enter broke the line in a table's cell.
    broken_at: Vec<usize>,
    /// Runs an action "in different CamelHumps mode".
    other_humps: bool,
    /// Comment with Line Comment is what was done last.
    commented_lines: bool,
    /// What is typed takes the place of what is there (`EditorEx.isInsertMode` is off).
    overwriting: bool,
    /// Where sticky selection was switched on, while it is.
    sticky_start: Option<Position>,
    /// What the kill ring's actions put in the clipboard, until the caret moves.
    kill: Option<text_actions::Kill>,
    other_texts: Option<expand_word::OtherTexts>,
    project_files: Option<path_suggestions::ProjectFiles>,
    writing: writing::Writing,
    expanded: Option<expand_word::Expansion>,
    expanded_from: Option<expand_word::ExpandedFrom>,
    changed_lines: on_save::ChangedLines,
    /// A caret kept trailing spaces that the next save strips.
    strip_later: bool,
    braces: braces::Cache,
    tag_tree: tag_tree::Cache,
    /// The snippets being filled in, one inside another.
    templates: Vec<snippet::Template>,
    /// What the next change of the text is made of, each with its start, its end and the new length, in order.
    parts_changed: Option<Vec<(usize, usize, usize)>>,
    action_provider: Option<context_actions::ActionProvider>,
    navigation: navigation::Navigation,
    links: links::Links,
    own_decorations: decorations::OwnDecorations,
    semantics: semantic::Semantics,
    refactoring: Option<Rc<dyn renaming::RefactoringProvider>>,
    command_provider: Option<Rc<dyn offered_commands::CommandProvider>>,
    /// What is marked in the text is of a command.
    marks_command: bool,
    renaming: Option<renaming::Renaming>,
    document: Arc<Document>,
    focus_handle: FocusHandle,
    scroll: Point<Pixels>,
    latching: jolt_ui::latching_scroll::LatchingScroll,
    /// The selection shared last with the middle button.
    shared: (Option<Position>, Position, usize),
    caret: Position,
    /// Where the carets are on their way, and how much of them shows.
    caret_animation: Rc<RefCell<caret_animation::CaretAnimation>>,
    blink_epoch: usize,
    blinker: usage_example::Blinker,
    /// The scheme that the text shows in, if not the editors'.
    own_scheme: Option<Arc<jolt_theme::EditorColorsScheme>>,
    sample: Option<color_sample::Sample>,
    console: Option<console::Console>,
    /// The font that the text shows in, if not the editors'.
    own_font: Option<font_sample::EditorFont>,
    preview_text: Option<font_sample::PreviewText>,
    /// The bounds of the last paint.
    painted: Rc<Cell<Bounds<Pixels>>>,
    line_widths: Rc<RefCell<line_widths::LineWidths>>,
    /// Whether the view got too short to show the caret, which was in it.
    caret_covered: Rc<Cell<bool>>,
    /// Whether the view got so large that it shows more than there is.
    past_end: Rc<Cell<bool>>,
    stripe: Entity<ErrorStripe>,
    horizontal: Entity<Scrollbar>,
    /// Where the selection started; the caret is its other end. None without a selection.
    anchor: Option<Position>,
    /// What up and down moves keep to through shorter lines.
    desired_x: Option<caret_moves::DesiredX>,
    /// How many columns the caret is into the tab at its place.
    in_tab: Option<(Position, usize)>,
    /// The x of the caret furthest past its line's end, from the text's left.
    far_caret: Cell<Pixels>,
    /// Where the caret is, and where in the rows shown, while it is in the space beside a wrap: a wrapped row's end, past it, or in
    /// the next one's indentation.
    beside_wrap: Option<(Position, Position)>,
    inlay_hints: inlay_hints::InlayHints,
    code_lenses: code_lens::CodeLenses,
    gaps: line_gaps::LineGaps,
    sticky: sticky_lines::StickyLines,
    folding: folding::Folding,
    fragment: fragment_hint::FragmentHint,
    caret_memory: Vec<((Position, Position), each_caret::CaretMemory)>,
    /// An action runs for one of several carets.
    for_each_caret: bool,
    /// A mouse selection in progress, and what it extends by.
    drag: Option<Granularity>,
    press: Option<mouse_carets::Press>,
    gutter_press: Option<gutter_mouse::GutterPress>,
    /// The word or line that clicks selected, and when (`mySavedSelectionStart`, `mySavedSelectionEnd`).
    clicked_selection: Option<(Span, std::time::Instant)>,
    drag_scroll: scrolling::DragScroll,
    /// The view is to scroll sideways to the caret with the next frame.
    reveal_column: bool,
    /// That scroll is one that shows the text's start if it can (`ScrollType.MAKE_VISIBLE`).
    reveal_from_start: bool,
    gliding: glide::Gliding,
    /// Text being composed by an input method, as character indexes.
    marked: Option<(usize, usize)>,
    /// The carets that aren't at an end of what they select. One counts while a caret is where it says.
    apart: Vec<CaretState>,
    undo: Vec<Edit>,
    /// Whether the last step's command may still move the carets.
    command_open: bool,
    /// What the running command is called, which may be nothing (`CommandProcessor.getCurrentCommandName`).
    command_name: Option<Option<SharedString>>,
    /// Whether something else was done since the last typing, which then doesn't go on in its step.
    typing_ended: bool,
    /// How many steps there are when the next one is to be undone together with the last (`runUndoTransparentAction`).
    joins_step: Option<usize>,
    redo: Vec<Edit>,
    /// The find bar's search over this editor.
    search: Option<SearchState>,
    /// Whether the find bar searches the selection only (`!FindModel.isGlobal`).
    search_in_selection: bool,
    /// The last step found no match further on (`SearchResults.myNotFoundState`).
    search_not_found: bool,
    find_ended: Option<find_next::Ended>,
    /// `SearchResults.getMatchesLimit`: from this many matches on none are highlighted but the current one.
    matches_limit: usize,
    /// The matches and the excluded ones the error stripe shows.
    search_marks: Option<(Vec<CharRange>, Vec<CharRange>)>,
    /// Matches excluded from replacing (`SearchResults.exclude`), kept until the bar closes: range markers, so they
    /// follow the text's changes.
    excluded: Vec<CharRange>,
    search_start: SearchStart,
    /// The selection the search made last, as anchor and caret.
    search_selected: Option<CaretState>,
    replace_text: Option<String>,
    replacement_preview: Option<ReplacementPreview>,
    /// The find bar above the text, while open (the editor's header component).
    search_bar: Option<Entity<SearchBar>>,
    forced_breadcrumbs: Option<bool>,
    /// See [`Self::set_room_above_find_bar`].
    room_above_find_bar: Pixels,
    _search_bar_events: Option<gpui::Subscription>,
    /// Embedded in a component (`EditorTextField`), with this placeholder while empty: no
    /// gutter, caret row, right margin, error stripe or inspection widget.
    embedded: Option<SharedString>,
    /// Text annotations in the gutter.
    annotation: Option<ShownAnnotation>,
    annotation_hover: annotations::AnnotationHover,
    /// The lines changed against the VCS base (`LineStatusTracker`), marked in the gutter.
    line_status: Option<Rc<Vec<crate::line_status::MarkedRange>>>,
    /// The changes of a document whose marks this editor doesn't show ([`Self::follow_annotated_changes`]).
    unmarked_changes: Option<Rc<Vec<crate::line_status::MarkedRange>>>,
    /// The pointer's height in the gutter's free painters area, which widens the VCS marker
    /// under it (`EditorGutterComponentImpl.updateFreePainters`, `getHoveredFreeMarkersY`).
    marker_hover_y: Option<Pixels>,
    /// An `EditorTextField`'s font, from the look and feel, its lines a font height apart; else the
    /// editor font.
    field_font: Option<(gpui::Font, Pixels)>,
    /// Its own, unlike the scheme's (`EditorColorSchemeDelegate`).
    font_size: Option<Pixels>,
    /// How far the wheel has turned without changing the font's size yet.
    wheel_turn: jolt_ui::wheel::Wheel,
    /// A press on the selected text.
    kept: Option<drag_text::Kept>,
    /// Where dragged text would go, for the caret to show there.
    drop_caret: Option<Position>,
    /// The screen's scale when it was last painted.
    device_scale: Cell<f32>,
    /// The field font keeps the scheme's line spacing (an `EditorTextField` inheriting its font).
    field_font_spaced: bool,
    /// `EditorEx.setOneLineMode`: Enter, Up, Down, the page keys and Tab are left to the component
    /// around it.
    one_line: bool,
    /// `EditorSettings.getLineCursorWidth`: the caret bar's width.
    caret_width: f32,
    /// The problems in the text, the topmost first.
    diagnostics: Rc<Vec<diagnostics::Diagnostic>>,
    /// Those of them that `set_own_diagnostics` gave.
    own_diagnostics: Vec<diagnostics::Diagnostic>,
    /// How bad the problems of the file as a whole are, which banners tell of.
    file_problems: Vec<diagnostics::FileProblem>,
    /// See [`Self::set_notices`].
    notices: Vec<context_actions::ContextAction>,
    /// What fixes `own_diagnostics`.
    own_fix: Option<crate::ContextAction>,
    /// The problems that the stripe's marks were made for.
    marked_diagnostics: Rc<Vec<diagnostics::Diagnostic>>,
    /// The range highlighters (`MarkupModel`), by layer, lowest first.
    highlighters: Rc<Vec<crate::markup::RangeHighlighter>>,
    bookmarks: Rc<Vec<gutter_icons::GutterBookmark>>,
    icon_tooltips: gutter_icons::IconTooltips,
    range_markers: fragment::RangeMarkers,
    /// The editor whose document this one's text is a part of.
    original: Option<gpui::WeakEntity<Editor>>,
    /// The line numbers of a comparison's side, which don't follow the settings' numeration.
    line_numbers: Option<fragment::LineNumbers>,
    /// How wide the gutter's icons have made their area (`myIconsAreaWidth`), and at which scale, with the icons shown or not.
    icons_area: std::cell::Cell<((f32, bool), f32)>,
    /// `SelectInEditorManagerImpl`'s highlight, while there is one: the caret it was made at, and
    /// its listeners.
    segment: Option<(Position, [gpui::Subscription; 2])>,
    /// `setVerticalScrollbarOrientation(VERTICAL_SCROLLBAR_LEFT)`: the scroll bar at the left and
    /// the gutter at the right, mirrored (`isMirrored`).
    mirrored: bool,
    /// `EditorFactory.createViewer`: the user can't change the text; the editor's owner can.
    viewer: bool,
    /// Drawn as a renderer (`setRendererMode`): see [`Editor::set_renderer_mode`].
    renderer_mode: bool,
    /// It shows no caret (`setCaretEnabled(false)`).
    caret_disabled: bool,
    /// `EditorSettings.isLineMarkerAreaShown` is off.
    line_markers_hidden: bool,
    /// The part of a file shown by itself, if it is one.
    excerpt: Option<excerpt::Excerpt>,
    /// The vertical scroll bar without an error stripe (`setErrorStripeVisible(false)`): a plain one that hides.
    plain_bar: Option<Entity<Scrollbar>>,
    /// Whether an embedded editor has scroll bars.
    field_bars: bool,
    field_margin: Option<hard_wrap::FieldMargin>,
    auto_wrap: Option<hard_wrap::AutoWrap>,
    /// Whether the text gets the full analysis (`FileHighlightingSetting.FORCE_HIGHLIGHTING`), as
    /// a project file's does; the status icon shows its finished analysis as `InspectionsOK`,
    /// or as `InspectionsOKEmpty` for text with less (a revision outside the project).
    inspected: Inspected,
    /// An edit by the owner, which a viewer takes.
    programmatic: bool,
    /// It only has the document of a file that no tab shows.
    unseen: bool,
    /// A file's editor's icons area starts at `START_ICON_AREA_WIDTH` and a gap follows it; a
    /// diff editor's line numbers take `DIFF_LINE_NUMBERS_COLOR` on the changes.
    kind: EditorKind,
    /// Where the caret goes in the view once the editor has a size.
    once_shown: Option<FirstScroll>,
    /// How far below the top of the view the caret's row goes once the editor has a size ([`ViewState`]).
    from_top_pending: Option<f32>,
    /// The syntax tree being made in the background, or one that could not be.
    parsing: Option<gpui::Task<()>>,
    highlights: highlighting::Cache,
}

/// `editor.max.caret.count`.
const MAX_CARET_COUNT: usize = 1000;

/// `HighlightManagerImpl.OCCURRENCE_LAYER`: just under the selection's.
const OCCURRENCE_LAYER: i32 = 5999;
/// `DiffDrawUtil.LST_LINE_MARKER_LAYER`.
const STATUS_LAYER: i32 = 5999;

/// A search over the editor (`SearchResults`): its matches as character ranges and the current
/// one, which is selected.
struct SearchState {
    search: Search,
    matches: Vec<(usize, usize)>,
    current: Option<usize>,
    /// The ranges searched, when only the selection is.
    area: Option<Vec<CharRange>>,
}

/// The search matches on the visible lines, as positions.
#[derive(Default)]
struct VisibleSearch {
    matches: Vec<Span>,
    /// Those parts of them outside the selection, touching ones joined.
    fills: Vec<Span>,
    selected: Vec<Span>,
    excluded: Vec<Span>,
    current: Option<Span>,
}

impl VisibleSearch {
    /// Takes those that are all in folded text, which `placeholder` gives the place of. They show on the placeholder instead.
    fn take_folded(&mut self, placeholder: impl Fn(Span) -> Option<Span>) -> Vec<Span> {
        let folded: Vec<_> = self.matches.iter().filter_map(|&span| placeholder(span)).collect();
        for spans in [&mut self.matches, &mut self.fills, &mut self.selected, &mut self.excluded] {
            spans.retain(|&span| placeholder(span).is_none());
        }
        self.current = self.current.filter(|&span| placeholder(span).is_none());
        folded
    }
}

/// The selection to come back to (`EditorSearchSession`'s start session markers): the last one the search itself
/// didn't make.
#[derive(Default)]
struct SearchStart {
    caret: Option<CaretState<usize>>,
    text: String,
}

/// A range of characters, start and end.
type CharRange = (usize, usize);
/// A range of text positions, start and end.
type Span = (Position, Position);

/// One undoable change: `removed` at `start` was replaced by `inserted`.
#[derive(Clone, Debug)]
struct Edit {
    extra_before: Vec<CaretState>,
    extra_after: Vec<CaretState>,
    start: usize,
    removed: String,
    inserted: String,
    caret_before: CaretState,
    /// Where its command left the caret, if that is known.
    after: Option<CaretState>,
    /// Typing merges into the previous edit (`CommandProcessor` groups consecutive typing).
    typing: bool,
    /// What its command is called, if that has a name.
    name: Option<SharedString>,
    /// The change of several files that this is a part of.
    command: Option<u64>,
    /// It is undone and redone together with the one before it.
    transparent: bool,
    /// Made where no editor was in view, whose carets say nothing (`CommandBuilder.currentEditorState` is that of the editor with
    /// the focus).
    unseen: bool,
    /// Undoing it asks first (`UndoConfirmationPolicy.REQUEST_CONFIRMATION`).
    asks: bool,
}

impl Edit {
    /// It only names its command (`MentionOnlyUndoableAction`).
    fn is_mention(&self) -> bool {
        self.removed.is_empty() && self.inserted.is_empty()
    }
}

/// How much of an analysis the text gets, which the icon over its stripe shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inspected {
    /// All of it, as a project file's (`minimumLevel` `FORCE_HIGHLIGHTING`).
    Fully,
    /// Less, as a file's revision's.
    Partly,
    /// None, without an icon: no file is behind the text (`ErrorStripeUpdateManager.repaintErrorStripePanel`).
    Not,
}

/// What a mouse selection extends by: characters, or the words or lines a double or triple click
/// started with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Granularity {
    Character,
    Word(Position, Position),
    Line(usize),
}

impl Focusable for Editor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The colors the editor paints with, from the editor color scheme.
#[derive(Clone)]
struct Colors {
    text: Hsla,
    caret: Hsla,
    caret_row: Option<Hsla>,
    line_numbers: Hsla,
    /// `DIFF_LINE_NUMBERS_COLOR`, when a diff editor uses it: it differs from `line_numbers`.
    diff_line_numbers: Option<Hsla>,
    /// The gutter's background (`getBackground`), the editor's.
    gutter_background: Hsla,
    /// The gutter's, if it isn't the text's.
    own_gutter: Option<Hsla>,
    line_number_on_caret_row: Option<Hsla>,
    separator: Option<Hsla>,
    right_margin: Option<Hsla>,
    /// `SimpleTextAttributes.GRAYED_ATTRIBUTES`: `UIUtil.getInactiveTextColor`.
    placeholder: Hsla,
    selection: Hsla,
    selection_inactive: Hsla,
    selected_text: Option<Hsla>,
    /// `TEXT_SEARCH_RESULT_ATTRIBUTES`: the background and BOXED frame of find matches.
    search_result: Option<Hsla>,
    /// Their text's color, where the scheme has one.
    search_result_text: Option<Hsla>,
    search_result_frame: Option<Hsla>,
    /// `CARET_COLOR`: the current match's rounded frame (`EditorLivePreviewPresentation`).
    current_match_frame: Hsla,
    selected_match_frame: Hsla,
    status_hover: Hsla,
    /// The outlines of a snippet's places: the current one's and the others'.
    templates: [Option<Hsla>; 2],
    blinking: Option<Hsla>,
    status_pressed: Hsla,
    status_button_radius: Pixels,
}

impl Colors {
    fn new(theme: &Theme, scheme: &jolt_theme::EditorColorsScheme) -> Self {
        let text = hsla(scheme.default_foreground());
        let color = |key: &str| scheme.color(key).map(hsla);
        Self {
            text,
            caret: color("CARET_COLOR").unwrap_or(text),
            caret_row: color("CARET_ROW_COLOR"),
            line_numbers: color("LINE_NUMBERS_COLOR").unwrap_or(text),
            gutter_background: hsla(scheme.default_background()),
            own_gutter: None,
            diff_line_numbers: color("DIFF_LINE_NUMBERS_COLOR").filter(|own| Some(*own) != color("LINE_NUMBERS_COLOR")),
            line_number_on_caret_row: color("LINE_NUMBER_ON_CARET_ROW_COLOR"),
            separator: color("INDENT_GUIDE"),
            right_margin: color("RIGHT_MARGIN_COLOR"),
            placeholder: theme.color_or("Component.infoForeground", 0x6F737A),
            // `SelectionModelImpl.getTextAttributes`: the inactive color while unfocused.
            selection: color("SELECTION_BACKGROUND").unwrap_or(gpui::hsla(0.6, 0.6, 0.32, 1.)),
            selection_inactive: color("SELECTION_BACKGROUND_INACTIVE").unwrap_or(gpui::hsla(0.6, 0.06, 0.32, 1.)),
            selected_text: color("SELECTION_FOREGROUND"),
            search_result: scheme.attributes("TEXT_SEARCH_RESULT_ATTRIBUTES").and_then(|a| a.background).map(hsla),
            search_result_text: scheme.attributes("TEXT_SEARCH_RESULT_ATTRIBUTES").and_then(|a| a.foreground).map(hsla),
            templates: ["LIVE_TEMPLATE_ATTRIBUTES", "LIVE_TEMPLATE_INACTIVE_SEGMENT"]
                .map(|key| scheme.attributes(key).and_then(|attributes| attributes.effect_color).map(hsla)),
            blinking: scheme.attributes("BLINKING_HIGHLIGHTS_ATTRIBUTES").and_then(|a| a.effect_color).map(hsla),
            search_result_frame: scheme.attributes("TEXT_SEARCH_RESULT_ATTRIBUTES").and_then(|a| a.effect_color).map(hsla),
            // `JBColor.WHITE`: the list's background in a dark theme.
            selected_match_frame: if theme.is_dark() { theme.color_or("List.background", 0x2B2D30) } else { gpui::white() },
            current_match_frame: color("CARET_COLOR").unwrap_or(gpui::hsla(0., 0., 0.81, 1.)),
            status_hover: color("ActionButton.hoverBackground")
                .unwrap_or_else(|| jolt_ui::current_theme::action_button::hover_background(theme)),
            status_pressed: color("ActionButton.pressedBackground")
                .unwrap_or_else(|| jolt_ui::current_theme::action_button::pressed_background(theme)),
            status_button_radius: jolt_ui::current_theme::radius(theme.int("Button.arc", 6)),
        }
    }
}

/// Frozen at drag start. Painting it never registers an input handler or
/// writes the miniature layout back into the live editor.
#[derive(Clone)]
pub struct EditorThumbnail {
    frame: Frame,
    gutter: GutterLayout,
    size: gpui::Size<Pixels>,
}
impl EditorThumbnail {
    pub fn size(&self) -> gpui::Size<Pixels> {
        self.size
    }
    pub fn render(&self, ratio: f32, cx: &App) -> impl IntoElement + use<> {
        let mut frame = self.frame.clone();
        let mut gutter = self.gutter;
        gutter.width *= ratio;
        gutter.line_numbers_x *= ratio;
        gutter.line_numbers_width *= ratio;
        gutter.annotations_width *= ratio;
        gutter.separator_x *= ratio;
        frame.thumbnail = true;
        frame.line_height *= ratio;
        frame.scroll = frame.scroll * ratio;
        frame.font_size *= ratio;
        frame.number_font_size *= ratio;
        frame.metrics.space_width *= ratio;
        frame.metrics.stub_width *= ratio;
        frame.metrics.ascent = (frame.metrics.ascent as f32 * ratio).round() as i32;
        frame.metrics.line_height = f32::from(frame.line_height).ceil() as i32;
        frame.metrics.font = FontMetrics::new(&frame.font.family, frame.font_size, gpui::FontWeight::NORMAL, cx);
        frame.number_metrics = FontMetrics::new(&frame.font.family, frame.number_font_size, gpui::FontWeight::NORMAL, cx);
        frame.caret_visible = false;
        frame.annotation = None;
        frame.canvas(gutter, true)
    }
}

/// Everything a paint needs, taken from the editor and theme when it renders.
#[derive(Clone)]
struct Frame {
    thumbnail: bool,
    /// A line of the sticky lines panel (`EditorImpl.isStickyLinePainting`).
    sticky: bool,
    /// A comparison's wavy lines, in place of what is folded.
    waves: Vec<unchanged_folds::Wave>,
    /// The lines without a number.
    unnumbered: Vec<usize>,
    excerpt: Option<excerpt::Excerpt>,
    line_numbers: Option<fragment::LineNumbers>,
    /// Text under the mouse is a link: the mouse pointer is a hand all over the editor.
    has_link: bool,
    line_height: Pixels,
    projection: Option<Rc<projection::Projection>>,
    /// The text that `document` shows.
    source: Arc<Document>,
    /// Whether lines are wrapped.
    wraps: bool,
    hints: inlay_hints::ShownHints,
    hint_style: Option<inlay_hints::HintStyle>,
    lenses: Option<code_lens::ShownLenses>,
    gaps: Vec<line_gaps::ShownGap>,
    /// How many of the hints at the caret's place are before it.
    caret_past_hints: usize,
    caret_in_tab: usize,
    /// Where the other carets are shown, with how many columns they are into a tab there, and what they select.
    secondary: Vec<(Position, usize)>,
    other_selections: Vec<Span>,
    /// The colors' scheme.
    scheme: Arc<jolt_theme::EditorColorsScheme>,
    embedded: Option<SharedString>,
    /// The caret is as wide as a character.
    block_caret: bool,
    document: Arc<Document>,
    scroll: Point<Pixels>,
    caret: Position,
    caret_visible: bool,
    caret_animation: Rc<RefCell<caret_animation::CaretAnimation>>,
    /// The carets' places in the text, and how far aside of them they are shown: the others' first.
    caret_places: Vec<(Position, usize)>,
    /// The x of the caret furthest past its line's end, from the text's left.
    far_caret: Pixels,
    /// Whether the caret row is marked in the gutter alone (a renderer's).
    caret_row_in_gutter: bool,
    /// The gutter is as wide as centers the text (`calcAnnotationExtraSize`).
    centered: bool,
    caret_width: f32,
    colors: Colors,
    font: Font,
    font_size: Pixels,
    bold_weight: gpui::FontWeight,
    metrics: EditorMetrics,
    number_font_size: Pixels,
    number_metrics: FontMetrics,
    painted: Rc<Cell<Bounds<Pixels>>>,
    line_widths: Rc<RefCell<line_widths::LineWidths>>,
    /// Whether the view got too short to show the caret, which was in it.
    caret_covered: Rc<Cell<bool>>,
    /// Whether the view got so large that it shows more than there is.
    past_end: Rc<Cell<bool>>,
    vertical_range: Rc<Cell<ScrollRange>>,
    horizontal_range: Rc<Cell<ScrollRange>>,
    entity: Entity<Editor>,
    focus_handle: FocusHandle,
    block: Option<crate::column::Block>,
    selection: Option<(Position, Position)>,
    focused: bool,
    /// Whether the selection is painted (`EditorImpl.isPaintSelection`): a one-line editor's only
    /// while it has the focus (`isSelectionPaintedOnlyWithFocus`; Swing has no focus owner in an
    /// inactive window).
    paint_selection: bool,
    /// The visible search matches, and those parts of them outside the selection, which wins
    /// where they overlap (`IterationState`: the higher layer's background).
    matches: Vec<(Position, Position)>,
    match_fills: Vec<(Position, Position)>,
    /// Those inside the selection, and those excluded from replacing.
    selected_matches: Vec<(Position, Position)>,
    excluded_matches: Vec<(Position, Position)>,
    current_match: Option<(Position, Position)>,
    /// The places of a snippet, with their outlines' colors.
    templates: Vec<([Span; 1], Hsla)>,
    /// Whether selection and highlighting end with the text (`EditorImpl.isHuggingHighlighting`).
    hugs: bool,
    /// Rounded selection and highlighting (`EditorSettings.rounded_highlighting`).
    rounded: bool,
    annotation: Option<ShownAnnotation>,
    /// The lines changed against the VCS base (`LineStatusTracker`), marked in the gutter.
    line_status: Option<Rc<Vec<crate::line_status::MarkedRange>>>,
    marker_hover_y: Option<Pixels>,
    /// The range highlighters, their exact ranges as visual positions.
    highlighters: Vec<PaintedHighlighter>,
    /// The lines of the pair of brackets at the caret, if they differ.
    brace_lines: Option<(usize, usize)>,
    tag_lines: Vec<(usize, usize, Hsla)>,
    diagnostics: Vec<diagnostics::PaintedDiagnostic>,
    /// The gutter at the right, painted mirrored.
    mirrored: bool,
    mirrored_inset: Pixels,
    /// A diff editor's: its line numbers take `DIFF_LINE_NUMBERS_COLOR` on the changes.
    diff: bool,
    /// The lines and columns it scrolls past the text (`EditorKind::additional`).
    additional: (f32, f32),
    /// The column of its right margin.
    right_margin: usize,
    right_margin_shown: bool,
    /// Whether lines between methods are shown.
    has_separators: bool,
    soft_margins: Vec<usize>,
    /// Where the syntax's attributes don't count (`TextAttributes.ERASE_MARKER`), in characters of the document.
    erased: Vec<std::ops::Range<usize>>,
    /// The places that blink, as the frame has them while they show, and their color.
    blinking: (Vec<Span>, Option<Hsla>),
    names: Rc<Vec<jolt_syntax::Span>>,
    highlights: highlighting::Cache,
    /// The vertical scroll bar's.
    bar_width: f32,
}

/// A range highlighter as a frame paints it: its exact range turned into visual positions.
#[derive(Clone)]
struct PaintedHighlighter {
    highlighter: crate::markup::RangeHighlighter,
    exact: Option<Span>,
}

impl Editor {
    /// Embeds the editor in a component (`EditorTextField`): no gutter, caret row, right margin,
    /// error stripe or inspection widget, and `placeholder` while it is empty.
    pub fn set_embedded(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.embedded = Some(placeholder.into());
        cx.notify();
    }

    /// The scroll bars of a field from `EditorTextFieldProvider`, with an error stripe
    /// (`ErrorStripeEditorCustomization.ENABLED`). A plain `EditorTextField` has none.
    pub fn show_field_bars(&mut self, cx: &mut Context<Self>) {
        self.field_bars = true;
        cx.notify();
    }

    /// Shows text annotations in the gutter (`EditorGutter.registerTextAnnotation`), or closes
    /// them (`closeAllAnnotations`).
    pub fn set_annotation(&mut self, annotation: Option<GutterAnnotation>, cx: &mut Context<Self>) {
        self.leave_annotation(cx);
        let changes = self.annotated_changes();
        self.annotation = annotation
            .map(|annotation| ShownAnnotation::new(annotation, changes.as_deref().map(Vec::as_slice), self.document.line_count(), cx));
        self.clamp_scroll(cx);
        cx.notify();
    }

    /// Annotations leave out the changes that `source` marks, whose document this editor shows without marks.
    pub fn follow_annotated_changes(&mut self, source: &gpui::Entity<Self>, cx: &mut Context<Self>) {
        let changes = source.read(cx).line_status.clone();
        let is_same = match (&self.unmarked_changes, &changes) {
            (Some(own), Some(theirs)) => Rc::ptr_eq(own, theirs),
            (own, theirs) => own.is_none() && theirs.is_none(),
        };
        if !is_same {
            self.unmarked_changes = changes;
            self.find_annotated_lines(cx);
        }
    }

    fn find_annotated_lines(&mut self, cx: &mut Context<Self>) {
        let changes = self.annotated_changes();
        if let Some(annotation) = &mut self.annotation {
            annotation.set_changes(changes.as_deref().map(Vec::as_slice), self.document.line_count());
            cx.notify();
        }
    }

    /// The changes that annotations leave out. The sample's annotations are by its own lines.
    fn annotated_changes(&self) -> Option<Rc<Vec<crate::line_status::MarkedRange>>> {
        self.line_status.clone().or_else(|| self.unmarked_changes.clone()).filter(|_| self.kind != EditorKind::ChangesSample)
    }

    /// Marks the lines changed against the VCS base in the gutter (`LineStatusMarkerRenderer`), or
    /// none.
    pub fn set_line_status(&mut self, ranges: Option<Vec<crate::line_status::MarkedRange>>, cx: &mut Context<Self>) {
        self.line_status = ranges.map(Rc::new);
        self.find_annotated_lines(cx);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    /// The changes with their marks: none where the settings hide these (`LocalLineStatusTracker.isAvailableAt`), and whole where
    /// lines with other white space look like all others (`isDetectWhitespaceChangedLines`).
    fn marked_changes(&self, cx: &App) -> Option<Rc<Vec<crate::line_status::MarkedRange>>> {
        let marks = cx.try_global::<EditorSettings>().map(|settings| settings.change_marks).unwrap_or_default();
        let changes = self.line_status.clone()?;
        if self.kind == EditorKind::ChangesSample || marks.in_gutter && marks.whitespace {
            return Some(changes);
        }
        let whole = || changes.iter().map(|marked| crate::line_status::MarkedRange { inner: None, ..marked.clone() }).collect();
        marks.in_gutter.then(|| Rc::new(whole()))
    }

    /// The changed ranges the gutter marks.
    pub fn line_status(&self, cx: &App) -> Vec<crate::line_status::LineStatusRange> {
        self.marked_changes(cx).iter().flat_map(|ranges| ranges.iter()).map(|marked| marked.range).collect()
    }

    /// What git's index has where a range of [`Self::line_status`] is, with the staging area.
    pub fn staged_lines(&self, range: &crate::line_status::LineStatusRange) -> Option<crate::line_status::StagedLines> {
        self.line_status.iter().flat_map(|ranges| ranges.iter()).find(|marked| marked.range == *range)?.staged
    }

    /// The blocks of changes at a height in the window (`LineStatusMarkerDrawUtil.getSelectedRanges`).
    fn line_status_at(&self, y: Pixels, cx: &App) -> Vec<crate::line_status::LineStatusRange> {
        let Some(ranges) = self.marked_changes(cx).filter(|_| self.embedded.is_none()) else { return Vec::new() };
        let line_height = f32::from(self.metrics(cx).line_height_px());
        let y = f32::from(y - self.painted.get().origin.y + self.scroll.y);
        // `EditorGutterComponentImpl.getActiveRendererByMouseEvent`: a marker that isn't `LineStatusMarkerRenderer`'s own is where
        // its lines are, or the one that removed lines were before.
        if self.kind == EditorKind::ChangesSample {
            let is_under = |range: &crate::line_status::LineStatusRange| {
                range.line1 as f32 * line_height < y && y <= range.line2.max(range.line1 + 1) as f32 * line_height
            };
            return ranges.iter().map(|marked| marked.range).filter(is_under).collect();
        }
        let row = |y: f32| (y / line_height).floor().max(0.) as usize;
        let projection = self.projection(cx);
        let blocks = marker_blocks(&ranges, &self.document, projection.as_deref(), (row(y - line_height), row(y + line_height - 1.)));
        blocks.into_iter().filter(|block| block.is_under(y, line_height)).flat_map(|block| block.ranges).collect()
    }

    /// Where a change's popup shows (`LineStatusMarkerPopupService.showPopupAt` with no mouse):
    /// under the caret's line, the popup's text over the editor's (`getEditorTextOffset`: the
    /// fragment's one-pixel border and two-pixel inset).
    pub fn line_status_anchor(&self, cx: &App) -> Point<Pixels> {
        let bounds = self.painted.get();
        let start = Position { line: self.caret.line, column: 0 };
        let row = self.projection(cx).map_or(start.line, |view| view.visual(start).line) + 1;
        let y = bounds.origin.y + self.metrics(cx).line_height_px() * row as f32 - self.scroll.y;
        point(self.line_status_anchor_x(cx), y)
    }

    /// `HintManagerImpl.getHintPosition` for the start of the caret's line: with that in a fold, the fold's start.
    fn line_status_anchor_x(&self, cx: &App) -> Pixels {
        let start = Position { line: self.caret.line, column: 0 };
        let shown = self.projection(cx).map_or(start, |view| view.visual(start));
        let x = px(self.x_of_shown(shown, cx).trunc()) - self.scroll.x;
        self.painted.get().origin.x + self.text_x(cx) + x - px(3.)
    }

    /// The changes whose marker is under a window point in the gutter's marker area
    /// (`LineStatusMarkerDrawUtil.isInsideMarkerArea`).
    fn line_status_under(&self, position: Point<Pixels>, cx: &App) -> Vec<crate::line_status::LineStatusRange> {
        let gutter = self.gutter(cx);
        let x = position.x - self.painted.get().origin.x;
        if self.mirrored || x < px(gutter.extra_right_free_painters_x()) || x >= px(gutter.width) {
            return Vec::new();
        }
        self.line_status_at(position.y, cx)
    }

    /// Whether the gutter shows text annotations (`isAnnotationsShown`).
    pub fn has_annotation(&self) -> bool {
        self.annotation.is_some()
    }

    fn gutter_scale(&self, cx: &App) -> crate::gutter::GutterScale {
        crate::gutter::GutterScale {
            editor: self.metrics(cx).scale,
            device: self.device_scale.get(),
            gaps: crate::gutter::GutterGaps::of(cx.theme()),
        }
    }

    /// The gutter's layout with the editor's annotations.
    fn gutter(&self, cx: &App) -> GutterLayout {
        if let Some(excerpt) = &self.excerpt {
            return excerpt.gutter(cx);
        }
        let annotations = self.annotation.as_ref().map(ShownAnnotation::area).unwrap_or_default();
        if matches!(self.kind, EditorKind::Template | EditorKind::Viewer) {
            return GutterLayout::none();
        }
        let file_editor = self.kind == EditorKind::MainEditor;
        let decorations = self.decorations(cx);
        let start = if file_editor && decorations.gutter_icons { crate::gutter::ICONS_AREA_WIDTH } else { 0. };
        let scale = self.gutter_scale(cx);
        let rows = self.icon_widths(cx);
        // `calcLineMarkerAreaWidth`: the area grows for its icons and stays that wide without them, until the
        // settings change.
        let settings = (scale.editor, decorations.gutter_icons);
        let widest = Some(self.icons_area.get()).filter(|(at, _)| *at == settings).map_or(0., |(_, width)| width);
        let icons = crate::markup::icons_area_width(
            scale.width(start).max(widest),
            rows.iter().map(Vec::as_slice),
            crate::gutter::GAP_BETWEEN_ICONS,
        );
        self.icons_area.set((settings, icons));
        let font_size = self.font_size.unwrap_or(cx.theme().editor_font_size);
        let numbers = decorations.line_numbers;
        let embedded = self.embedded.is_some();
        // `DiffLineNumberConverter.getMaxLineNumber`.
        let lines = self.document.line_count();
        let largest = self.line_numbers.map_or(lines, |numbers| numbers.number(lines - 1).unwrap_or(0));
        let gap_after_icons = file_editor && decorations.gutter_icons;
        let layout = gutter_layout(largest, embedded, numbers, annotations, icons, gap_after_icons, (font_size, scale), cx);
        // `getFoldingAreaWidth`: none without the folding outline in an editor not a file's.
        if self.line_markers_hidden {
            return layout.without_line_markers(scale.gaps);
        }
        let layout = match self.kind {
            EditorKind::Sample | EditorKind::Console => GutterLayout::only_folding(scale),
            EditorKind::Preview => layout.without_folding_area(),
            EditorKind::MainEditor if self.embedded.is_none() && !self.has_arrows(cx) => layout.without_folding_outline(),
            _ => layout,
        };
        if self.is_distraction_free(cx) && !self.mirrored {
            let extra = match DISTRACTION_FREE_MARGIN.count() {
                -1 => layout.extra_width_to_center(self.view_width().into(), self.centered_width(cx), scale),
                margin => margin as f32,
            };
            return layout.with_extra_width(extra, crate::ViewMode::get(cx).distraction_free);
        }
        layout
    }

    /// The width that centered text has up to its right margin, in whole spaces (`EditorUtil.getPlainSpaceWidth`).
    fn centered_width(&self, cx: &App) -> f32 {
        self.document.right_margin() as f32 * string_width(self.metrics(cx).space_width)
    }

    /// `EditorImpl.isInDistractionFreeMode`, of a file's editor: in presentation mode as well.
    fn is_distraction_free(&self, cx: &App) -> bool {
        self.kind == EditorKind::MainEditor
            && self.embedded.is_none()
            && (crate::ViewMode::get(cx).distraction_free || jolt_ui::ide_scale::is_presentation_mode(cx))
    }

    /// `setVerticalScrollbarOrientation`: with the bar on the left, the gutter goes to the right
    /// and paints mirrored, and the text keeps clear of the bar (`JBViewport.ViewBorder`).
    pub fn set_vertical_scrollbar_left(&mut self, left: bool, cx: &mut Context<Self>) {
        self.mirrored = left;
        self.update_stripe_marks(cx);
        cx.notify();
    }

    /// A viewer of a text that is no file's.
    pub fn text_viewer(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(Arc::new(Document::from_text(text)), window, cx);
        editor.set_kind(EditorKind::Viewer, cx);
        editor.set_viewer(true, cx);
        editor
    }

    /// Whether the user can't change the text (`EditorFactory.createViewer`).
    pub fn set_viewer(&mut self, viewer: bool, cx: &mut Context<Self>) {
        self.viewer = viewer;
        cx.notify();
    }

    /// `EditorTextField.setEnabled`: a disabled one is a gray viewer without a caret (`setCaretEnabled`).
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.caret_disabled = !enabled;
        self.set_viewer(!enabled, cx);
    }

    /// Makes this an editor that nobody sees, which has the document of a file without a tab: its changes leave the carets of the
    /// editors that follow it alone when they are undone.
    pub fn set_unseen(&mut self) {
        self.unseen = true;
    }

    /// `EditorImpl.setRendererMode`: a viewer that shows no caret (`isCaretShown`), whose caret row
    /// is marked in the gutter only (`IterationState` takes no caret row attributes), and which no
    /// action finds (`EditorComponentImpl.uiDataSnapshot`), so that only the mouse works in it.
    pub fn set_renderer_mode(&mut self, cx: &mut Context<Self>) {
        self.renderer_mode = true;
        self.set_viewer(true, cx);
    }

    /// `setLineMarkerAreaShown(false)`, in an editor not a file's.
    pub fn hide_line_markers(&mut self, cx: &mut Context<Self>) {
        self.line_markers_hidden = true;
        cx.notify();
    }

    pub fn is_viewer(&self) -> bool {
        self.viewer
    }

    pub fn set_inspected(&mut self, inspected: Inspected, cx: &mut Context<Self>) {
        self.inspected = inspected;
        cx.notify();
    }

    /// What the editor is for, a file's editor unless told otherwise.
    pub fn kind(&self) -> EditorKind {
        self.kind
    }

    pub fn set_kind(&mut self, kind: EditorKind, cx: &mut Context<Self>) {
        self.kind = kind;
        if !kind.error_stripe_visible() && self.plain_bar.is_none() {
            let this = cx.weak_entity();
            let scroll_to = move |offset, _: &mut Window, cx: &mut App| {
                this.update(cx, |editor, cx| {
                    editor.scroll.y = offset;
                    editor.clamp_scroll(cx);
                    editor.scrolled_by_hand(cx);
                    cx.notify();
                })
                .ok();
            };
            self.plain_bar = Some(cx.new(|_| Scrollbar::new(Axis::Vertical, true, scroll_to)));
        }
        self.wrap_by_name(cx);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    /// `caretModel.moveToOffset`, then `scrollToCaret(ScrollType.CENTER)`: one caret at
    /// `offset`, nothing selected, the view centered on it, now or once the editor has a size.
    pub fn move_caret_and_center(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.move_caret_to(self.position_of(offset.min(self.document.len_chars())), cx);
        if self.painted.get().size.height > px(0.) {
            self.scroll_caret_to_center(cx);
        } else {
            self.once_shown = Some(FirstScroll::Center);
        }
    }

    /// `scrollToCaret(ScrollType.RELATIVE)` as a text field gets the focus (`EditorTextField.requestFocus`), which has a
    /// size only once it shows.
    pub fn scroll_to_caret_once_shown(&mut self, cx: &mut Context<Self>) {
        self.once_shown = Some(FirstScroll::Relative);
        cx.notify();
    }

    /// `DiffUtil.moveCaret`: the caret to a line's start, one caret, nothing selected; it
    /// doesn't scroll.
    pub fn move_caret_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.move_caret_to(Position { line, column: 0 }, cx);
    }

    /// `CaretModel.moveToLogicalPosition`, in the text there is: one caret, nothing selected; it doesn't scroll. What is folded
    /// there expands.
    pub fn move_caret_to(&mut self, position: Position, cx: &mut Context<Self>) {
        self.secondary.clear();
        self.anchor = None;
        self.column_mode = false;
        let line = position.line.min(self.document.line_count().saturating_sub(1));
        self.caret = Position { line, column: position.column.min(self.document.line_len(line)) };
        self.forget_apart();
        self.beside_wrap = None;
        self.in_tab = None;
        self.desired_x = None;
        self.set_past_hints(0);
        self.forget_folded_caret();
        self.layout.reveal(self.caret_offset());
        self.restart_blink(cx);
        cx.notify();
    }

    /// The lines and columns to scroll past the text, a page of lines if the settings say so.
    fn additional(&self, cx: &App) -> (f32, f32) {
        // `EditorTextField.setupTextFieldEditor`, `EditorTextFieldProviderImpl.applyDefaultSettings`.
        let is_field = self.embedded.is_some() || self.one_line;
        let field_columns = if self.field_bars { ADDITIONAL_COLUMNS } else { 1. };
        let (lines, mut columns) = if is_field { (0., field_columns) } else { self.kind.additional() };
        // `shouldRespectAdditionalColumns`.
        let bounds = self.painted.get();
        if self.soft_wraps() && self.text_width(cx) <= bounds.size.width - self.beside_text(&self.gutter(cx), cx) {
            columns = 0.;
        }
        if is_field || self.kind != EditorKind::MainEditor || !cx.try_global::<crate::GeneralSettings>().is_some_and(|it| it.page_at_bottom)
        {
            return (lines, columns);
        }
        // `EditorSizeManager.getPreferredHeight`.
        let height = bounds.size.height / self.metrics(cx).line_height_px();
        ((height - 2.).max(1.), columns)
    }

    /// The largest vertical scroll offset (`getVerticalScrollBar().getMaximum()` less the
    /// visible height).
    pub fn max_scroll_y(&self, cx: &App) -> Pixels {
        let metrics = self.metrics(cx);
        let (bounds, widest) = (self.painted.get(), self.text_width(cx));
        let gutter = self.gutter(cx);
        let projection = self.projection(cx);
        let doc = projection.as_ref().map_or(&self.document, |p| &p.doc);
        scroll_ranges(doc, &metrics, bounds, widest, self.beside_text(&gutter, cx), self.scroll, self.additional(cx)).0.max_offset()
    }

    /// Where the text starts in the editor's bounds: past the gutter, or, mirrored, past the
    /// vertical bar's width.
    fn text_left(&self, bounds: Bounds<Pixels>, gutter: &GutterLayout, cx: &App) -> Pixels {
        bounds.origin.x + if self.mirrored { mirrored_text_inset(cx) } else { px(gutter.width) }
    }

    /// The same from the bounds' left.
    pub(super) fn text_x(&self, cx: &App) -> Pixels {
        if self.mirrored { mirrored_text_inset(cx) } else { px(self.gutter(cx).width) }
    }

    /// Where the content component starts, from the bounds' left: beside the gutter, unless that is at the right.
    fn content_left(&self, cx: &App) -> Pixels {
        if self.mirrored { px(0.) } else { px(self.gutter(cx).width) }
    }

    /// The width beside the text: the gutter, and, mirrored, the vertical bar's width.
    fn beside_text(&self, gutter: &GutterLayout, cx: &App) -> Pixels {
        px(gutter.width) + if self.mirrored { mirrored_text_inset(cx) } else { px(0.) }
    }

    /// The document's whole text.
    pub fn text(&self) -> String {
        self.document.text(0, self.document.len_chars())
    }

    pub fn new(document: Arc<Document>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        cx.on_focus(&focus_handle, window, |this, _, cx| {
            this.caret_animation.borrow_mut().motion.gained_focus = true;
            this.restart_blink(cx);
        })
        .detach();
        cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.hint = None;
            this.blink_epoch += 1;
            cx.notify();
        })
        .detach();
        cx.observe_global::<crate::GeneralSettings>(|this, cx| {
            this.wrap_by_name(cx);
            this.clamp_scroll(cx);
            cx.notify();
        })
        .detach();
        // The marks of changes on the scroll bar are an option.
        cx.observe_global::<EditorSettings>(Self::update_stripe_marks).detach();
        cx.observe_global::<crate::code_style::CodeStylesChanged>(|this, cx| {
            if let Some(document) = this.document.with_new_code_style() {
                this.document = Arc::new(document);
                this.wrap_by_name(cx);
                this.clamp_scroll(cx);
                cx.notify();
            }
        })
        .detach();
        let this = cx.weak_entity();
        let line_height = Self::editor_metrics(cx).line_height_px();
        let stripe = cx.new(|_| {
            let this = this.clone();
            ErrorStripe::new(
                // `EditorScrollableIncrementProvider`: pages end on whole lines.
                move |range, up| {
                    let (y, h, lh) = (f32::from(range.offset), f32::from(range.viewport), f32::from(line_height));
                    px(if up { y - lh * ((y - h) / lh).floor() } else { lh * ((y + h) / lh).floor() - y })
                },
                move |offset, _, cx| {
                    this.update(cx, |editor, cx| {
                        editor.scroll.y = offset;
                        editor.clamp_scroll(cx);
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        cx.subscribe_in(&stripe, window, |this, _, event: &error_stripe::StripeClicked, window, cx| {
            this.on_stripe_click(event.0, window, cx)
        })
        .detach();
        let horizontal = cx.new(|_| {
            let this = this.clone();
            Scrollbar::new(Axis::Horizontal, true, move |offset, _, cx| {
                this.update(cx, |editor, cx| {
                    editor.scroll.x = offset;
                    editor.clamp_scroll(cx);
                    cx.notify();
                })
                .ok();
            })
        });
        let mut editor = Self {
            document,
            whole_occurrence: false,
            wrap_occurrence: false,
            layout: Default::default(),
            column_mode: false,
            hint: None,
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
            hint_hidden: false,
            hover: Default::default(),
            inspection: Default::default(),
            selection_toolbar: Default::default(),
            level: Default::default(),
            level_handler: None,
            stripe_hover: Default::default(),
            light_bulb: Default::default(),
            completion: Default::default(),
            parameters: Default::default(),
            occurrences: Default::default(),
            tab_outs: Vec::new(),
            quoted_at: Vec::new(),
            spaced_at: Vec::new(),
            broken_at: Vec::new(),
            grouped: None,
            tag_names: None,
            other_humps: false,
            commented_lines: false,
            overwriting: false,
            sticky_start: None,
            kill: None,
            other_texts: None,
            project_files: None,
            writing: Default::default(),
            expanded: None,
            expanded_from: None,
            changed_lines: Default::default(),
            strip_later: false,
            braces: Default::default(),
            tag_tree: Default::default(),
            templates: Vec::new(),
            parts_changed: None,
            navigation: Default::default(),
            links: Default::default(),
            own_decorations: Default::default(),
            semantics: Default::default(),
            refactoring: None,
            command_provider: None,
            marks_command: false,
            renaming: None,
            action_provider: None,
            focus_handle,
            scroll: Point::default(),
            latching: Default::default(),
            shared: Default::default(),
            caret: Position::default(),
            caret_animation: Rc::new(RefCell::new(caret_animation::CaretAnimation::new(cx.background_executor().now()))),
            blink_epoch: 0,
            blinker: usage_example::Blinker::default(),
            own_scheme: None,
            sample: None,
            console: None,
            own_font: None,
            preview_text: None,
            painted: Rc::default(),
            line_widths: Rc::default(),
            caret_covered: Default::default(),
            past_end: Default::default(),
            stripe,
            horizontal,
            secondary: Vec::new(),
            anchor: None,
            desired_x: None,
            beside_wrap: None,
            inlay_hints: Default::default(),
            code_lenses: Default::default(),
            gaps: Default::default(),
            sticky: Default::default(),
            folding: Default::default(),
            fragment: Default::default(),
            in_tab: None,
            far_caret: Cell::new(px(0.)),
            caret_memory: Vec::new(),
            for_each_caret: false,
            drag: None,
            press: None,
            gutter_press: None,
            clicked_selection: None,
            drag_scroll: Default::default(),
            reveal_column: false,
            reveal_from_start: false,
            gliding: Default::default(),
            marked: None,
            apart: Vec::new(),
            undo: Vec::new(),
            command_open: false,
            command_name: None,
            typing_ended: false,
            joins_step: None,
            redo: Vec::new(),
            search: None,
            search_in_selection: false,
            search_not_found: false,
            find_ended: None,
            matches_limit: MATCHES_LIMIT,
            search_marks: None,
            excluded: Vec::new(),
            search_start: Default::default(),
            search_selected: None,
            replace_text: None,
            replacement_preview: None,
            search_bar: None,
            forced_breadcrumbs: None,
            room_above_find_bar: px(0.),
            _search_bar_events: None,
            embedded: None,
            annotation: None,
            annotation_hover: Default::default(),
            line_status: None,
            unmarked_changes: None,
            marker_hover_y: None,
            field_font: None,
            font_size: None,
            wheel_turn: Default::default(),
            kept: None,
            drop_caret: None,
            device_scale: Cell::new(window.scale_factor()),
            field_font_spaced: false,
            one_line: false,
            caret_width: CARET_WIDTH,
            diagnostics: Rc::default(),
            own_diagnostics: Vec::new(),
            file_problems: Vec::new(),
            notices: Vec::new(),
            own_fix: None,
            marked_diagnostics: Rc::default(),
            highlighters: Rc::default(),
            bookmarks: Rc::default(),
            icon_tooltips: Default::default(),
            range_markers: Default::default(),
            original: None,
            line_numbers: None,
            icons_area: Default::default(),
            segment: None,
            mirrored: false,
            viewer: false,
            renderer_mode: false,
            caret_disabled: false,
            line_markers_hidden: false,
            excerpt: None,
            plain_bar: None,
            field_bars: false,
            field_margin: None,
            auto_wrap: None,
            inspected: Inspected::Fully,
            programmatic: false,
            unseen: false,
            kind: EditorKind::MainEditor,
            once_shown: None,
            from_top_pending: None,
            parsing: None,
            highlights: Default::default(),
        };
        editor.wrap_by_name(cx);
        editor.wrap_if_very_long(cx);
        editor
    }

    pub fn viewport(&self) -> (usize, f32, f32) {
        (self.caret_offset(), self.scroll.x.into(), self.scroll.y.into())
    }
    pub fn restore_viewport(&mut self, (offset, x, y): (usize, f32, f32), cx: &mut Context<Self>) {
        self.caret = self.position_of(offset);
        self.anchor = None;
        self.secondary.clear();
        self.scroll = point(px(x.max(0.)), px(y.max(0.)));
        cx.notify();
    }

    /// EditorWindow.split shares the document and undo history, with independent carets and scroll positions.
    pub fn sync_document(&mut self, source: &gpui::Entity<Self>, cx: &mut Context<Self>) {
        let source = source.read(cx);
        let view = self.viewport();
        self.renaming = None;
        let (folds, gaps) = (self.synced_folds(source), self.synced_gaps(source));
        self.document = source.document.clone();
        self.diagnostics = source.diagnostics.clone();
        // `LineStatusTracker`: one for the document, whichever editors mark its changes.
        if self.line_status.is_some() && source.line_status.is_some() {
            self.line_status = source.line_status.clone();
        }
        self.take_names(source);
        self.take_inlay_hints(source);
        self.take_links(source);
        self.take_code_lenses(source);
        self.take_steps(source);
        self.changed_lines = source.changed_lines.clone();
        self.writing.access = source.writing.access.clone();
        let last = std::mem::take(&mut self.layout);
        self.layout.folds = folds;
        (self.layout.soft, self.layout.soft_chosen, self.layout.forced) = (last.soft, last.soft_chosen, last.forced);
        self.gaps = gaps;
        self.wrap_if_very_long(cx);
        self.find_again();
        self.restore_viewport(view, cx);
    }

    pub fn document(&self) -> &Arc<Document> {
        &self.document
    }

    /// The scroll position (`ScrollingModel`'s visible area's origin).
    pub fn scroll_position(&self) -> Point<Pixels> {
        self.scroll
    }

    /// Scrolls to `position`, kept within the scrollable range (`ScrollingModel.scrollVertically`
    /// and `scrollHorizontally`).
    pub fn set_scroll_position(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.reveal_column = false;
        if self.scroll != position {
            self.scroll = position;
            self.clamp_scroll(cx);
            cx.notify();
        }
    }

    /// The gutter's icons area offset (`getIconAreaOffset`) and where the line marker free
    /// painters start after it (`getLineMarkerFreePaintersAreaOffset`).
    pub fn gutter_icons_x(&self, cx: &App) -> (f32, f32) {
        let gutter = self.gutter(cx);
        (gutter.icons_x, gutter.icons_x + gutter.icons_width)
    }

    /// Scrolls as the wheel over the editor does: for a component that passes its wheel on to
    /// the editor (`MouseEventAdapter.redispatch`).
    pub fn scroll_by_wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.on_scroll(event, window, cx);
    }

    /// The bounds the editor's text and gutter painted in last.
    pub fn painted_bounds(&self) -> Bounds<Pixels> {
        self.painted.get()
    }

    /// Where the text shows, beside the gutter (the content component's visible rectangle).
    pub fn text_bounds(&self, cx: &App) -> Bounds<Pixels> {
        let bounds = self.painted_bounds();
        let left = point(self.content_left(cx), px(0.));
        Bounds::new(bounds.origin + left, gpui::size(bounds.size.width - px(self.gutter(cx).width), bounds.size.height))
    }

    /// `DiffDrawUtil.lineToY` less the scroll: a document line's top (or bottom) from the top of
    /// the editor's view.
    pub fn line_y(&self, line: usize, start: bool, cx: &App) -> Pixels {
        self.metrics(cx).line_height_px() * line_row(&self.document, self.projection(cx).as_deref(), line, start) as f32 - self.scroll.y
    }

    /// Where a line starts (`Editor.logicalPositionToXY`): ones past the text are below all there is.
    pub fn line_start_y(&self, line: usize, cx: &App) -> Pixels {
        let count = self.document.line_count();
        if line < count {
            return self.line_y(line, true, cx);
        }
        let rows = self.projection(cx).map_or(count, |view| view.doc.line_count());
        self.metrics(cx).line_height_px() * (rows + line - count) as f32 - self.scroll.y
    }

    /// The same with the empty rows that belong to the line: those above it, and those below it if it is the last
    /// (`includeInlays`).
    pub fn line_area_y(&self, line: usize, start: bool, cx: &App) -> Pixels {
        let projection = self.projection(cx);
        let row = line_row(&self.document, projection.as_deref(), line, start);
        let beside =
            projection.and_then(|view| view.empty_rows(if start { row.checked_sub(1)? } else { row }.min(view.doc.line_count() - 1)));
        let row = match beside {
            Some(rows) if start => rows.start,
            // Those above the next line are that one's.
            Some(rows) if line + 1 == self.document.line_count() => rows.end,
            _ => row,
        };
        self.metrics(cx).line_height_px() * row as f32 - self.scroll.y
    }

    /// The row where a document line starts, counting folds and wraps (`logicalToVisualPosition`).
    pub fn row_of_line(&self, line: usize, cx: &App) -> usize {
        line_row(&self.document, self.projection(cx).as_deref(), line, true)
    }

    /// The document line that `row` is of (`visualToLogicalPosition`).
    pub fn line_of_row(&self, row: usize, cx: &App) -> usize {
        self.projection(cx).map_or(row, |view| {
            let last = view.doc.line_count() - 1;
            view.logical(Position { line: row.min(last), column: 0 }).line + row.saturating_sub(last)
        })
    }

    /// The height of a line (`getLineHeight`).
    pub fn line_height(&self, cx: &App) -> Pixels {
        self.metrics(cx).line_height_px()
    }

    pub fn caret(&self) -> Position {
        self.caret
    }

    /// Gives the editor an `EditorTextField`'s font (`setFontInheritedFromLAF`), lines a font
    /// height apart.
    pub fn set_field_font(&mut self, font: gpui::Font, size: Pixels, cx: &mut Context<Self>) {
        self.field_font = Some((font, size));
        cx.notify();
    }

    /// An `EditorTextField`'s font (`setupEditorFont` with `myInheritSwingFont`): the component's
    /// font, its lines spaced as the colors scheme spaces them unless the editor has one line.
    pub fn set_editor_field_font(&mut self, font: gpui::Font, size: Pixels, cx: &mut Context<Self>) {
        self.field_font_spaced = true;
        self.set_field_font(font, size, cx);
    }

    /// `EditorTextField.selectAll` for a new text, with the caret at its end.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.secondary.clear();
        let last_line = self.document.line_count() - 1;
        self.anchor = Some(Position::default());
        let end = Position { line: last_line, column: self.document.line_len(last_line) };
        self.move_caret(end, cx);
    }

    /// `EditorTextField.selectAll`: the caret stays.
    pub fn select_all_around_caret(&mut self, cx: &mut Context<Self>) {
        self.secondary.clear();
        let last_line = self.document.line_count() - 1;
        let end = Position { line: last_line, column: self.document.line_len(last_line) };
        self.select_around_caret((Position::default(), end), cx);
    }

    /// `SelectInEditorManagerImpl.selectInEditor` without the normal selection: the caret at the
    /// range's start and the range highlighted as a search result, until the caret moves or the
    /// editor gains the focus.
    pub fn highlight_segment(&mut self, start: usize, end: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.move_caret_and_center(start, cx);
        let moved = cx.observe_self(|this, cx| {
            if this.segment.as_ref().is_some_and(|(caret, _)| *caret != this.caret) {
                this.release_segment(cx);
            }
        });
        let focused = cx.on_focus(&self.focus_handle, window, |this, _, cx| this.release_segment(cx));
        self.segment = Some((self.caret, [moved, focused]));
        // `HighlighterLayer.LAST + 1`.
        let highlighter = crate::markup::RangeHighlighter::search_result(start, end, SEGMENT_LAYER, cx);
        self.set_highlighters(vec![highlighter], cx);
    }

    /// `releaseAll`.
    pub fn release_segment(&mut self, cx: &mut Context<Self>) {
        if self.segment.take().is_some() {
            self.set_highlighters(Vec::new(), cx);
        }
    }

    /// OpenFileDescriptor navigation uses character offsets in the target document.
    pub fn select_range(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        self.secondary.clear();
        self.column_mode = false;
        self.anchor = Some(self.position_of(start));
        self.move_caret(self.position_of(end), cx);
        // An editor that hasn't been shown has no visible area to center in yet.
        if self.painted.get().size.height > px(0.) {
            self.scroll_caret_to_center(cx);
        } else {
            self.once_shown = Some(FirstScroll::Center);
        }
    }

    /// `CaretModel.moveToOffset` to a line's start and `scrollToCaret(ScrollType.CENTER)`: what is selected stays selected,
    /// and other carets stay.
    pub fn go_to_line_start(&mut self, line: usize, cx: &mut Context<Self>) {
        let line = line.min(self.document.line_count().saturating_sub(1));
        self.move_to(self.own_caret().with_caret(Position { line, column: 0 }), cx);
        self.merge_carets();
        self.scroll_caret_to_center(cx);
    }

    /// Whether an input method has text here that it isn't done with.
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// The caret's offset in characters (`CaretModel.getOffset`).
    pub fn caret_offset(&self) -> usize {
        self.char_index(self.caret)
    }

    pub fn multiple_carets(&self) -> bool {
        !self.secondary.is_empty()
    }

    /// Replaces a character range as one undoable edit, as another component does (`Document.replaceString`): the carets,
    /// the selections and the view stay with what is around the change.
    pub fn replace_text(&mut self, start: usize, end: usize, text: &str, cx: &mut Context<Self>) {
        self.replace_text_as(start, end, text, false, cx);
    }

    fn replace_text_as(&mut self, start: usize, end: usize, text: &str, typing: bool, cx: &mut Context<Self>) {
        let followed = self.before_edits(&self.trimmed(&[(start..end, text.to_owned())]), cx);
        self.edit_following(start, end, text, typing, followed, cx);
    }

    pub fn replace_range(&mut self, start: usize, end: usize, text: &str, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.programmatic, true);
        self.edit(start, end, text, false, cx);
        self.programmatic = was;
    }

    pub fn set_text(&mut self, text: &str, offset: usize, cx: &mut Context<Self>) {
        self.anchor = None;
        let was = std::mem::replace(&mut self.programmatic, true);
        self.edit(0, self.document.len_chars(), text, false, cx);
        self.programmatic = was;
        let position = self.position_of(offset.min(self.document.len_chars()));
        self.move_caret(position, cx);
    }

    /// `EditorTextField.setText`: another text, the caret and the selection where they were, or at its end where they were at the
    /// old one's.
    pub fn swap_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let (old, new) = (self.document.len_chars(), text.chars().count());
        let moved = |at: usize| if at == old && old > 0 { new } else { at.min(new) };
        let caret = moved(self.caret_offset());
        let anchor = self.anchor.map(|anchor| moved(self.char_index(anchor)));
        self.set_text(text, caret, cx);
        self.anchor = anchor.filter(|anchor| *anchor != caret).map(|anchor| self.position_of(anchor));
    }

    /// Shows a live template's text as another language's (`TemplateEditorUtil.setHighlighter`).
    pub fn set_template_language(&mut self, language: Option<&str>, cx: &mut Context<Self>) {
        let mut document = Document::clone(&self.document);
        document.set_template_language(language);
        self.document = Arc::new(document);
        cx.notify();
    }

    /// `setLineCursorWidth`: `EditorTextField`'s editors have a one-pixel caret.
    pub fn set_line_cursor_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.caret_width = width;
        cx.notify();
    }

    /// `setOneLineMode(true)`.
    pub fn set_one_line(&mut self, cx: &mut Context<Self>) {
        self.one_line = true;
        cx.notify();
    }

    /// `EditorView.measureMetrics`: the font's height times the scheme's line spacing, or 1 in
    /// one-line mode; a field font stands for a text area's (no spacing) unless it is an editor
    /// text field's ([`Self::set_editor_field_font`]).
    fn metrics(&self, cx: &App) -> EditorMetrics {
        if let Some(own) = &self.own_font {
            return EditorMetrics::new(&own.font.family, own.size, own.spacing, cx);
        }
        match &self.field_font {
            Some((font, size)) => {
                let of_scheme = Spacing::of(cx.theme());
                let mut spacing = if self.field_font_spaced { of_scheme } else { Spacing::NONE };
                if self.one_line {
                    spacing.line = 1.;
                }
                let metrics = EditorMetrics::new(&font.family, *size, spacing, cx);
                // `getScale` takes the scheme's spacing off, although one line has none.
                EditorMetrics { scale: if self.one_line { metrics.scale / of_scheme.line } else { metrics.scale }, ..metrics }
            }
            None => {
                let (_, size) = self.font(cx);
                EditorMetrics::new(&cx.theme().editor_font_family, size, Spacing::of(cx.theme()), cx)
            }
        }
    }

    fn font(&self, cx: &App) -> (gpui::Font, Pixels) {
        if let Some(own) = &self.own_font {
            return (own.font.clone(), own.size);
        }
        self.field_font.clone().unwrap_or_else(|| (cx.theme().editor_font(), self.font_size.unwrap_or(cx.theme().editor_font_size)))
    }

    /// The weight of bold text (`FontPreferences.getBoldSubFamily`).
    fn bold_weight(&self, cx: &App) -> gpui::FontWeight {
        self.own_font.as_ref().map_or(cx.theme().editor_bold_weight, |own| own.bold_weight)
    }

    fn editor_metrics(cx: &App) -> EditorMetrics {
        let theme = cx.theme();
        EditorMetrics::new(&theme.editor_font_family, theme.editor_font_size, Spacing::of(theme), cx)
    }

    fn move_caret(&mut self, position: Position, cx: &mut Context<Self>) {
        self.hint = None;
        if self.sticky_start.is_none() {
            self.kill = None;
        }
        self.completion_disturbed(cx);
        let line = position.line.min(self.document.line_count().saturating_sub(1));
        let end = self.document.line_len(line);
        let column = if self.has_virtual_space(cx) { position.column } else { position.column.min(end) };
        let from = std::mem::replace(&mut self.caret, Position { line, column });
        // `caretPositionChanged`: whatever else is selected.
        if let Some(start) = self.sticky_start
            && self.caret != from
        {
            self.anchor = Some(start).filter(|start| *start != self.caret);
        }
        self.forget_apart();
        if column > end || self.anchor.is_some_and(|anchor| self.in_text(anchor) != anchor) {
            self.put_own_caret(self.own_caret());
        }
        self.beside_wrap = None;
        self.in_tab = None;
        self.set_past_hints(0);
        self.forget_folded_caret();
        self.layout.reveal(self.caret_offset());
        self.scroll_to_caret(cx);
        self.restart_blink(cx);
    }

    /// How far it scrolls, down and sideways.
    fn max_scroll(&self, cx: &App) -> Point<Pixels> {
        let metrics = self.metrics(cx);
        let (bounds, widest) = (self.painted.get(), self.text_width(cx));
        let gutter = self.gutter(cx);
        let projection = self.projection(cx);
        let range = scroll_ranges(
            projection.as_ref().map_or(&self.document, |p| &p.doc),
            &metrics,
            bounds,
            widest.max(self.far_caret.get()),
            self.beside_text(&gutter, cx),
            self.scroll,
            self.additional(cx),
        );
        point(range.1.max_offset(), range.0.max_offset())
    }

    fn clamp_scroll(&mut self, cx: &App) {
        let most = self.max_scroll(cx);
        self.scroll = point(self.scroll.x.clamp(px(0.), most.x), self.scroll.y.clamp(px(0.), most.y));
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.zoom_by_wheel(event, window, cx) {
            return;
        }
        let line_height = self.metrics(cx).line_height_px();
        self.hint = None;
        self.close_link(cx);
        let swipe = event.delta.pixel_delta(line_height, self.painted.get().size);
        let scrolls = self.max_scroll(cx).map(|most| most > px(0.));
        let delta = self.latching.keep(swipe, scrolls, cx.background_executor().now());
        self.reveal_column = false;
        let before = self.scroll;
        self.scroll.x -= delta.x;
        self.scroll.y -= delta.y;
        self.clamp_scroll(cx);
        if !event.modifiers.shift {
            self.scrolled_by_hand(cx);
        }
        // One with nothing more to show leaves the wheel to the pane around it (`JBScrollPane`), but for the part of a
        // slanted swipe that it ignored.
        if self.scroll != before || delta != swipe && delta == Point::default() {
            cx.stop_propagation();
        }
        cx.notify();
    }

    /// Starts or updates a search (`SearchResults.updateThreadSafe`): finds the matches and picks
    /// the current one. `select` selects it and scrolls to it, as typing in the find bar does; the
    /// first search when the bar opens leaves the selection alone. Returns the match count, or an
    /// error for a bad regex.
    pub fn set_search(&mut self, query: &str, options: SearchOptions, select: bool, cx: &mut Context<Self>) -> Result<usize, String> {
        self.hint = None;
        self.search_not_found = false;
        let Some(search) = Search::new(query, options).filter(|_| !Search::is_vague(query, options)) else {
            self.search = None;
            cx.notify();
            return Ok(0);
        };
        let search = match search {
            Ok(search) => search,
            Err(error) => {
                self.search = None;
                cx.notify();
                return Err(error);
            }
        };
        let area = self.search_area();
        let matches = search.find_within(&self.document, area.as_deref());
        let current = self.cursor_for(&matches);
        let count = matches.len();
        self.search = Some(SearchState { search, matches, current, area });
        if select {
            self.select_current_match(cx);
        } else {
            self.update_replacement_preview(cx);
            cx.notify();
        }
        Ok(count)
    }

    /// `LivePreview.isBelowMatchesLimit`: the search, while it has few enough matches to highlight.
    fn highlighted_search(&self) -> Option<&SearchState> {
        self.search.as_ref().filter(|state| state.matches.len() < self.matches_limit)
    }

    /// `SearchResults.setMatchesLimit`: highlights any number of matches, or up to [`MATCHES_LIMIT`].
    pub(crate) fn highlight_all_matches(&mut self, all: bool) {
        self.matches_limit = if all { usize::MAX } else { MATCHES_LIMIT };
    }

    /// Whether there are more matches than are highlighted (`EditorSearchSession.searchResultsUpdated`).
    pub(crate) fn too_many_matches(&self) -> bool {
        self.search.as_ref().is_some_and(|state| state.matches.len() > self.matches_limit)
    }

    /// `EditorSelectionSearchAreaProvider`: the selections, when only they are searched.
    fn search_area(&self) -> Option<Vec<CharRange>> {
        self.search_in_selection.then(|| {
            let spans = match self.block() {
                Some(block) => {
                    let at = |line, column| crate::column::position(&self.document, line, column);
                    (block.first..=block.last).map(|line| (at(line, block.left), at(line, block.right))).collect()
                }
                None => self.ranges(),
            };
            spans.into_iter().map(|(a, b)| (self.char_index(a), self.char_index(b))).collect()
        })
    }

    /// Finds the matches again after the text or the selection changed.
    fn find_again(&mut self) {
        let area = self.search_area();
        if let Some(state) = self.search.as_mut() {
            state.matches = state.search.find_within(&self.document, area.as_deref());
            state.area = area;
        }
    }

    /// `LivePreviewController`'s selection listener: a search in the selection follows it, the current match staying
    /// while it is still found (`tryToRepairOldCursor`).
    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.search else { return };
        if state.area == self.search_area() {
            return;
        }
        let old = state.current.and_then(|index| state.matches.get(index).copied());
        self.find_again();
        let matches = self.search.as_ref().map(|state| state.matches.clone()).unwrap_or_default();
        let current = old.and_then(|old| matches.iter().position(|range| *range == old)).or_else(|| self.cursor_for(&matches));
        if let Some(state) = self.search.as_mut() {
            state.current = current;
        }
        self.update_replacement_preview(cx);
    }

    /// The stripe's marks for the matches and the problems, when those have changed since.
    fn update_search_marks(&mut self, cx: &mut Context<Self>) {
        let shown = self.highlighted_search().map(|state| (state.matches.clone(), self.excluded.clone()));
        if shown != self.search_marks || !Rc::ptr_eq(&self.diagnostics, &self.marked_diagnostics) {
            self.search_marks = shown;
            self.marked_diagnostics = self.diagnostics.clone();
            self.update_stripe_marks(cx);
        }
    }

    pub(crate) fn search_in_selection(&self) -> bool {
        self.search_in_selection
    }

    /// `FindModel.setGlobal`; the find bar searches again after it.
    pub(crate) fn set_search_in_selection(&mut self, on: bool) {
        self.save_search_start();
        self.search_in_selection = on;
    }

    /// `EditorSearchSession.saveInitialSelection`: remembers the selection unless the search made it.
    fn save_search_start(&mut self) {
        let own = self.own_caret();
        if self.search_selected != Some(own) {
            self.search_start =
                SearchStart { caret: Some(own.moved(|at| self.char_index(at))), text: self.selected_text().unwrap_or_default() };
            self.search_selected = Some(self.own_caret());
        }
    }

    /// The text that was selected before the search selected anything.
    pub(crate) fn search_start_text(&mut self) -> &str {
        self.save_search_start();
        &self.search_start.text
    }

    /// `EditorSearchSession.restoreInitialCaretPositionAndSelection`.
    pub(crate) fn restore_search_start(&mut self, cx: &mut Context<Self>) {
        self.save_search_start();
        let Some(start) = self.search_start.caret else { return };
        let start = start.moved(|at| self.position_of(at.min(self.document.len_chars())));
        if self.own_caret() == start {
            return;
        }
        self.secondary.clear();
        self.move_to(start, cx);
        self.search_selected = Some(self.own_caret());
        cx.notify();
    }

    /// `FindUtil.configureFindModel`: the text to look for, the selected one or `last`, and whether only the
    /// selection is searched, as Replace does for one of several lines.
    fn configure_search(&self, replace: bool, regex: bool, last: String) -> (String, bool) {
        /// `editor.max.search.selection.length`: a longer text isn't put in the field.
        const MAX_SELECTION_LENGTH: usize = 10_000;
        let last = if last.contains('\n') { String::new() } else { last };
        match self.selected_text().filter(|text| !text.is_empty()) {
            Some(text) if text.contains('\n') && replace => (String::new(), true),
            Some(text) if text.chars().count() > MAX_SELECTION_LENGTH => (last, false),
            Some(text) if regex => (crate::search::escape_to_regexp(&text), false),
            Some(text) => (text, false),
            None => (last, false),
        }
    }

    /// `FindInProjectUtil.initStringToFindFromDataContext`: the text a search in files starts from,
    /// the selection (of the `focused` editor), escaped for a regular expression, else the open
    /// find bar's query, and the bar's replacement.
    pub fn text_to_find(&self, focused: bool, regex: bool, cx: &App) -> Option<(String, Option<String>)> {
        /// `initStringToFindWithSelection`: a longer selection isn't taken.
        const MAX_LENGTH: usize = 10_000;
        if let Some(text) = self.selected_text().filter(|text| focused && !text.is_empty()) {
            let text = Some(text).filter(|text| text.encode_utf16().count() < MAX_LENGTH)?;
            return Some((if regex { crate::search::escape_to_regexp(&text) } else { text }, None));
        }
        let bar = self.search_bar.as_ref()?.read(cx);
        Some((bar.query(cx).0, Some(bar.replacement(cx))))
    }

    /// `SearchResults.updateCursor`: the match holding the caret, its end included; else the
    /// first inside the selection; else the first from the caret, wrapping to the first.
    fn cursor_for(&self, matches: &[(usize, usize)]) -> Option<usize> {
        let caret = self.char_index(self.caret);
        if let Some(index) = matches.iter().position(|&(start, end)| start <= caret && caret <= end) {
            return Some(index);
        }
        if let Some((from, to)) = self.selection().map(|(a, b)| (self.char_index(a), self.char_index(b)))
            && let Some(index) = matches.iter().position(|&(start, end)| start >= from && end <= to)
        {
            return Some(index);
        }
        first_from(matches, caret)
    }

    pub fn has_search_bar(&self) -> bool {
        self.search_bar.is_some()
    }

    /// How far the find bar of `editor` keeps away from what is above.
    pub fn set_room_above_find_bar(editor: &Entity<Self>, room: Pixels, cx: &mut App) {
        if editor.read(cx).room_above_find_bar == room {
            return;
        }
        let bar = editor.update(cx, |editor, _| {
            editor.room_above_find_bar = room;
            editor.search_bar.clone()
        });
        if let Some(bar) = bar {
            bar.update(cx, |bar, cx| bar.set_room_above(room, cx));
        }
    }

    /// The editor's width, as last painted.
    pub(crate) fn view_width(&self) -> Pixels {
        self.painted.get().size.width
    }

    /// `EditorHeaderPanel.validateTree`: when the header grows or shrinks, the scroll position
    /// moves with it so the text stays where it was on screen.
    pub(crate) fn header_resized(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        let mut bounds = self.painted.get();
        bounds.size.height -= delta;
        self.painted.set(bounds);
        self.scroll.y += delta;
        self.clamp_scroll(cx);
        cx.notify();
    }

    /// `IncrementalFindAction`: opens the find bar, or switches its mode. The search starts from
    /// the selection when it is on one line, otherwise from the last search; the first search
    /// leaves the selection alone.
    fn open_search(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = self.search_bar.clone() {
            let (last, options) = bar.read(cx).query(cx);
            let (text, in_selection) = self.configure_search(replace, options.regex, last);
            self.set_search_in_selection(in_selection);
            // Later: the bar searches this editor.
            bar.update(cx, |bar, cx| bar.configure(replace, text, window, cx));
            return;
        }
        let settings = cx.try_global::<FindSettings>().cloned().unwrap_or_default();
        self.search_selected = None;
        let (text, in_selection) = self.configure_search(replace, settings.options.regex, settings.text);
        self.set_search_in_selection(in_selection);
        self.add_search_bar(replace, text, settings.options, window, cx);
        if let Some(bar) = self.search_bar.clone() {
            bar.update(cx, |bar, cx| bar.focus_search(window, cx));
        }
    }

    /// Opens the find bar to look for `text`, the focus staying in the editor (`EditorSearchSession.start`).
    fn open_search_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let options = cx.try_global::<FindSettings>().cloned().unwrap_or_default().options;
        self.search_selected = None;
        self.set_search_in_selection(false);
        self.add_search_bar(false, text.to_owned(), SearchOptions { regex: false, ..options }, window, cx);
    }

    fn add_search_bar(&mut self, replace: bool, text: String, options: SearchOptions, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.weak_entity();
        let project = window.window_handle().window_id();
        let bar = cx.new(|cx| SearchBar::new(editor, replace, &text, options, project, cx));
        self._search_bar_events = Some(cx.subscribe_in(&bar, window, |this, _, event: &SearchBarEvent, window, cx| match event {
            SearchBarEvent::Close => this.close_search(window, cx),
            SearchBarEvent::FindAll(text, options) => cx.emit(EditorEvent::FindAll(text.clone(), *options)),
        }));
        let room = self.room_above_find_bar;
        bar.update(cx, |bar, cx| bar.set_room_above(room, cx));
        let height = bar.read(cx).shown_height();
        // The first search leaves the selection alone (`initLivePreview`).
        let error = self.set_search(&text, options, false, cx).err();
        cx.set_global(find_next::FindNext::Search(find_next::FindModel::new(text.clone(), options)));
        bar.update(cx, |bar, cx| {
            bar.set_error(error);
            bar.replace_text_changed(cx);
        });
        self.search_bar = Some(bar);
        self.header_resized(height, cx);
    }

    /// Closes the find bar: its highlights go, the selection stays, and the editor has focus.
    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.search_bar.take() else { return };
        self.hint = None;
        bar.update(cx, |bar, cx| bar.remember(cx));
        self._search_bar_events = None;
        let height = bar.read(cx).shown_height();
        self.search = None;
        self.search_in_selection = false;
        self.search_not_found = false;
        self.excluded.clear();
        self.set_replace_text(None, cx);
        window.focus(&self.focus_handle, cx);
        self.header_resized(-height, cx);
    }

    /// `SearchResults.exclude`: excludes the current match from replacing, or includes it again,
    /// and moves to the next.
    pub(crate) fn toggle_exclude_current(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.search.as_mut() else { return };
        let Some(current) = state.current.and_then(|index| state.matches.get(index).copied()) else { return };
        match self.excluded.iter().position(|range| *range == current) {
            Some(index) => {
                self.excluded.remove(index);
            }
            None => self.excluded.push(current),
        }
        self.search_step(true, cx);
    }

    /// Whether the current match is left out of replacing (`SearchResults.isExcluded`).
    pub(crate) fn current_excluded(&self) -> bool {
        let Some(state) = &self.search else { return false };
        state.current.and_then(|index| state.matches.get(index)).is_some_and(|range| self.excluded.contains(range))
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        cx.notify();
    }

    /// The current match's number (1-based) and the match count.
    pub fn search_position(&self) -> Option<(usize, usize)> {
        let state = self.search.as_ref()?;
        Some((state.current.map_or(0, |index| index + 1), state.matches.len()))
    }

    /// Moves to the next or previous match (`SearchResults.nextOccurrence`/`prevOccurrence`): the
    /// first starting at or after the caret, or the last ending before it. Past the last a hint says so, and the next
    /// step goes on from the other end.
    pub fn search_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.search_move(forward, false, cx);
    }

    /// `AddOccurrenceAction`: the next match gets a caret and a selection of its own.
    pub(crate) fn add_next_match(&mut self, cx: &mut Context<Self>) {
        self.search_move(true, true, cx);
    }

    fn search_move(&mut self, forward: bool, keep: bool, cx: &mut Context<Self>) {
        self.hint = None;
        let from_the_end = std::mem::take(&mut self.search_not_found);
        let caret = self.char_index(self.caret);
        let Some(state) = self.search.as_mut() else { return };
        // In the selection the caret doesn't move: on from the current match.
        let current = state.area.as_ref().and(state.current).and_then(|index| state.matches.get(index).copied());
        let caret = current.map_or(caret, |(start, end)| if forward { end } else { start + 1 });
        let next = if forward {
            state.matches.iter().position(|&(start, _)| start >= caret)
        } else {
            state.matches.iter().rposition(|&(_, end)| end < caret)
        };
        let next = next.or_else(|| {
            let end = if forward { 0 } else { state.matches.len().checked_sub(1)? };
            (from_the_end && end < state.matches.len()).then_some(end)
        });
        let Some(next) = next else { return self.search_ended(forward, cx) };
        // `moveCursorTo`: the carets stay only while the current match has one.
        let selected = state.current.and_then(|index| state.matches.get(index)).map(|range| range.1);
        state.current = Some(next);
        let (start, end) = state.matches[next];
        let keep = keep
            && selected.is_some_and(|end| {
                let end = self.position_of(end);
                self.caret == end || self.secondary.iter().any(|span| span.1 == end)
            });
        if keep {
            self.save_search_start();
            self.promote((self.position_of(start), self.position_of(end)), cx);
            self.search_selected = Some(self.own_caret());
            self.scroll_caret_to_center(cx);
            self.update_replacement_preview(cx);
        } else {
            self.select_current_match(cx);
        }
    }

    /// `SearchResults.setNotFoundState`, `FindUtil.processNotFound`: no match further on.
    fn search_ended(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(state) = &self.search else { return };
        self.search_not_found = true;
        let query = state.search.query().to_owned();
        let again = !self.search_in_selection && !state.matches.is_empty();
        let offset = state.current.and_then(|index| state.matches.get(index)).map_or(self.caret_offset(), |range| range.1);
        self.show_not_found(&query, (forward, true), again, offset, cx);
    }

    /// `RemoveOccurrenceAction`: the last caret added goes, or the only one drops its selection.
    pub(crate) fn remove_match(&mut self, cx: &mut Context<Self>) {
        self.hint = None;
        self.save_search_start();
        let current = if self.secondary.is_empty() {
            let start = self.selection().map_or(self.caret, |(start, _)| start);
            self.anchor = None;
            self.move_caret(start, cx);
            None
        } else {
            self.pop_caret(cx);
            let matches = self.search.as_ref().map(|state| state.matches.clone()).unwrap_or_default();
            self.cursor_for(&matches)
        };
        self.search_selected = Some(self.own_caret());
        if let Some(state) = self.search.as_mut() {
            state.current = current;
        }
        self.update_replacement_preview(cx);
        cx.notify();
    }

    /// `EditorUtil.notifyMaxCarets`.
    fn max_carets_hint(&mut self, cx: &mut Context<Self>) {
        let count = MAX_CARET_COUNT.to_string();
        let text = jolt_ui::popup_menu::ActionTexts::message("messages.EditorBundle", "editor.max.carets.hint", &[&count], cx);
        self.information_hint(text.unwrap_or_default(), cx);
    }

    /// `EditorSearchSession.selectAllOccurrences`: a caret and a selection for every match, the view going to the
    /// first from the caret on when `reveal`.
    pub(crate) fn select_all_matches(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.hint = None;
        let spans: Vec<Span> = self
            .search
            .iter()
            .flat_map(|state| &state.matches)
            .map(|&(start, end)| (self.position_of(start), self.position_of(end)))
            .collect();
        if spans.len() > MAX_CARET_COUNT {
            return self.max_carets_hint(cx);
        }
        let before = self.caret;
        let Some((&(start, end), others)) = spans.split_last() else { return };
        self.column_mode = false;
        self.secondary = others.to_vec();
        self.anchor = Some(start);
        self.caret = end;
        self.desired_x = None;
        if reveal && let Some(&(_, next)) = spans.iter().find(|span| span.1 >= before) {
            self.scroll_to_center(next, cx);
        }
        self.restart_blink(cx);
        cx.notify();
    }

    fn select_current_match(&mut self, cx: &mut Context<Self>) {
        self.update_replacement_preview(cx);
        let Some((start, end)) = self.search.as_ref().and_then(|state| state.matches.get(state.current?).copied()) else {
            cx.notify();
            return;
        };
        if self.search_in_selection {
            // `SelectionManager.updateSelection`: the selection stays, and a match out of sight is scrolled to.
            let start = self.position_of(start);
            self.layout.reveal(self.char_index(start));
            let line_height = self.metrics(cx).line_height_px();
            let top = line_height * self.projection(cx).map_or(start, |p| p.visual(start)).line as f32 - self.scroll.y;
            if top < px(0.) || top >= self.painted.get().size.height {
                self.scroll_to_center(start, cx);
            }
            cx.notify();
            return;
        }
        self.save_search_start();
        self.secondary.clear();
        // `SelectionManager.updateSelection`: the caret at the match's end, the match selected, and
        // the view scrolled with `ScrollType.CENTER`.
        self.anchor = Some(self.position_of(start));
        self.caret = self.position_of(end);
        self.layout.reveal(end);
        self.desired_x = None;
        self.search_selected = Some(self.own_caret());
        self.scroll_caret_to_center(cx);
        self.restart_blink(cx);
    }

    fn scroll_caret_to_center(&mut self, cx: &App) {
        self.scroll_to_center(self.caret, cx);
    }

    /// Replaces the current match and moves to the next one.
    /// An error for a malformed replacement.
    pub(crate) fn has_matches(&self) -> bool {
        self.search.as_ref().is_some_and(|state| !state.matches.is_empty())
    }

    pub fn replace_current(&mut self, replace: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(state) = self.search.as_ref() else { return Ok(()) };
        let Some((start, end)) = state.current.and_then(|index| state.matches.get(index).copied()) else { return Ok(()) };
        let Some(text) = state.search.replacer(&self.document).replacement(start, end, replace)? else { return Ok(()) };
        let after = self.replace_match(start, end, &text, cx);
        self.refresh_search(after, cx);
        Ok(())
    }

    /// One edit of a replacement; a selection that is searched stays around it. Returns where to search on from.
    fn replace_match(&mut self, start: usize, end: usize, text: &str, cx: &mut Context<Self>) -> usize {
        if self.search_in_selection && !self.viewer {
            self.replace_text(start, end, text, cx);
            start + text.chars().count()
        } else {
            self.edit(start, end, text, false, cx);
            self.char_index(self.caret)
        }
    }

    /// What the find bar replaces matches by while it is in its replace mode, for the balloon at
    /// the current one (`LivePreview.showReplacementPreview`).
    pub(crate) fn set_replace_text(&mut self, replace: Option<String>, cx: &mut Context<Self>) {
        self.replace_text = replace;
        self.update_replacement_preview(cx);
    }

    fn update_replacement_preview(&mut self, cx: &mut Context<Self>) {
        let preview = self.search.as_ref().zip(self.replace_text.as_ref()).and_then(|(state, replace)| {
            let (start, end) = state.matches.get(state.current?).copied()?;
            if !state.search.options().regex {
                return None;
            }
            let text = state.search.replacer(&self.document).replacement(start, end, replace).ok()??;
            let position = jolt_ui::balloon::Position::Below;
            (text != *replace).then_some(ReplacementPreview { start, end, text, position, pane_inset: 0. })
        });
        self.set_replacement_preview(preview, cx);
    }

    /// Shows a replacement's balloon at its match.
    pub fn set_replacement_preview(&mut self, preview: Option<ReplacementPreview>, cx: &mut Context<Self>) {
        if self.replacement_preview != preview {
            self.replacement_preview = preview;
            cx.notify();
        }
    }

    /// The replacement's balloon while its match shows (`BalloonPositionTracker`).
    fn replacement_balloon(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let preview = self.replacement_preview.clone().filter(|preview| preview.end <= self.document.len_chars())?;
        let metrics = self.metrics(cx);
        let view = self.projection(cx);
        // `visualPositionToXY`, in whole pixels.
        let xy = |offset: usize| {
            let position = self.position_of(offset);
            let position = view.as_ref().map_or(position, |p| p.visual(position));
            (self.x_of_shown(position, cx).trunc(), (position.line as i32 * metrics.line_height) as f32)
        };
        let (start, end) = (xy(preview.start), xy(preview.end));
        let (gutter, scroll, line_height) = (px(self.gutter(cx).width), self.scroll, metrics.line_height_px());
        let text_x = self.text_x(cx);
        Some(jolt_ui::size_aware::with_allocation(move |bounds, window, cx| {
            let size = gpui::size(bounds.size.width - gutter, bounds.size.height);
            if !crate::replacement::inside_visible_area(start, scroll, size, line_height) {
                return gpui::Empty.into_any_element();
            }
            let below = if preview.position == jolt_ui::balloon::Position::Below { line_height } else { px(0.) };
            let origin = bounds.origin + point(text_x, px(0.)) - scroll;
            let target = (f32::from(origin.x) + ((start.0 + end.0) / 2.).trunc(), f32::from(origin.y + below) + end.1);
            crate::replacement::render(&preview, target, window, cx)
        }))
    }

    /// Replaces every match, from the last so earlier ranges stay valid, as one undo step.
    /// An error for a malformed replacement, with the matches before it replaced (`FindUtil.replace`).
    pub fn replace_all(&mut self, replace: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(state) = self.search.as_ref() else { return Ok(()) };
        let replacer = state.search.replacer(&self.document);
        let mut replacements: Vec<(usize, usize, String)> = Vec::new();
        let mut result = Ok(());
        let mut last = None;
        for &(start, end) in state.matches.iter().filter(|range| !self.excluded.contains(range)) {
            // An empty match found twice is replaced once (`FindUtil.replace` goes on past it).
            if last.replace((start, end)) == Some((start, end)) {
                continue;
            }
            match replacer.replacement(start, end, replace) {
                Ok(Some(text)) => replacements.push((start, end, text)),
                Ok(None) => {}
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        drop(replacer);
        let excluded = ranges_after_replacing(&self.excluded, &replacements);
        let (Some(&(first, _, _)), Some(&(_, last, _))) = (replacements.first(), replacements.last()) else { return result };
        let mut replaced = String::new();
        let mut from = first;
        for (start, end, text) in &replacements {
            replaced.push_str(&self.document.text(from, *start));
            replaced.push_str(text);
            from = *end;
        }
        // `CaretModel.moveToOffset`: the caret goes to the last match, the view stays.
        let scroll = self.scroll;
        self.replace_match(first, last, &replaced, cx);
        self.scroll = scroll;
        self.clamp_scroll(cx);
        self.excluded = excluded;
        self.find_again();
        let matches = self.search.as_ref().map(|state| state.matches.clone()).unwrap_or_default();
        let current = self.cursor_for(&matches);
        if let Some(state) = self.search.as_mut() {
            state.current = current;
        }
        self.update_replacement_preview(cx);
        cx.notify();
        result
    }

    fn refresh_search(&mut self, from: usize, cx: &mut Context<Self>) {
        self.find_again();
        let Some(state) = self.search.as_mut() else { return };
        // `updateCursor` just after a replacement: the next match, and none after the last.
        self.search_not_found = false;
        state.current = state.matches.iter().position(|&(start, _)| start >= from);
        if state.current.is_none() {
            self.search_ended(true, cx);
        }
        self.select_current_match(cx);
    }

    /// The search matches between two character indexes, and the current one, for painting.
    /// The excluded matches come apart from the others.
    fn visible_matches(&self, from: usize, to: usize) -> (Vec<CharRange>, Vec<CharRange>, Option<CharRange>) {
        let Some(state) = &self.search else { return Default::default() };
        let current = state.current.and_then(|index| state.matches.get(index).copied());
        if self.highlighted_search().is_none() {
            return (Vec::new(), Vec::new(), current);
        }
        let first = state.matches.partition_point(|&(_, end)| end < from);
        let (excluded, visible) =
            state.matches[first..].iter().take_while(|&&(start, _)| start <= to).partition(|range| self.excluded.contains(range));
        (visible, excluded, current)
    }

    /// The caret position widget's text (`PositionPanel.getPositionText`): the line and the column
    /// counting tabs as expanded, then the selected characters and line breaks.
    pub fn position_text(&self) -> String {
        if !self.secondary.is_empty() {
            return format!("{} carets", self.secondary.len() + 1);
        }
        if let Some(block) = self.block() {
            return format!("{} carets", block.last - block.first + 1);
        }
        let column = crate::column::logical(&self.document, self.caret) + self.in_tab();
        let mut text = format!("{}:{}", self.caret.line + 1, column + 1);
        if let Some((start, end)) = self.selection() {
            let chars = self.char_index(end) - self.char_index(start);
            text.push_str(&format!(" ({chars} {}", if chars == 1 { "char" } else { "chars" }));
            let breaks = end.line - start.line;
            if breaks > 0 {
                text.push_str(&format!(", {breaks} line {}", if breaks == 1 { "break" } else { "breaks" }));
            }
            text.push(')');
        }
        text
    }

    pub fn edit_menu_state(&self, window: &Window, cx: &App) -> Option<EditMenuState> {
        let in_search_field = self.search_bar.as_ref().is_some_and(|bar| bar.read(cx).is_focused(window, cx));
        if !in_search_field && !self.focus_handle.is_focused(window) {
            return None;
        }
        let selection = self.selection();
        Some(EditMenuState {
            in_comparison: false,
            problem: self.problem_at(self.caret_offset(), cx).is_some(),
            changes: self.line_status.is_some().then(|| {
                let (line, ranges) = (self.caret.line, self.line_status(cx));
                (crate::line_status::next_range(&ranges, line).is_some(), crate::line_status::previous_range(&ranges, line).is_some())
            }),
            change_selected: self.is_some_change_selected(cx),
            decorations: self.decorations(cx),
            breadcrumbs: None,
            soft_wraps: self.soft_wraps(),
            can_fold: self.can_fold_selection(),
            column_mode: self.column_mode,
            in_search_field,
            selection: self.has_selection(),
            rich_copy: crate::GeneralSettings::get(cx).rich_copy,
            undo: self.can_undo(cx).0,
            redo: self.can_undo(cx).1,
            can_fill: self.document.syntax().is_none(),
            can_auto_indent: crate::auto_indent::is_supported(&self.document),
            can_fold_blocks: self.can_fold_blocks(),
            can_surround: self.can_surround(),
            can_insert_template: !self.viewer && !self.one_line,
            can_unwrap: self.can_unwrap(),
            markdown: (self.is_markdown() && !self.viewer).then_some([(true, false); _]),
            can_move_element: crate::statement_moving::has_elements(&self.document, self.caret, self.selection()),
            multiple_lines: crate::line_actions::permutation_range(&self.document, selection).is_some(),
            comments: crate::comments::available(&self.document),
            refactorings: self.refactorings(cx),
            structure: self.navigation.has_structure(cx),
            hierarchies: self.navigation.hierarchies(cx),
            documentation: self.documentation_provider().is_some(),
            parameters: self.has_parameter_info(cx),
        })
    }

    /// Whether there is anything to undo, and to redo (`UndoManager.isUndoAvailable`, `isRedoAvailable`).
    pub fn can_undo(&self, cx: &App) -> (bool, bool) {
        match self.original() {
            Some(original) => original.read(cx).can_undo(cx),
            None => (!self.undo.is_empty(), !self.redo.is_empty()),
        }
    }

    pub fn column_mode(&self) -> bool {
        self.column_mode
    }

    fn block(&self) -> Option<crate::column::Block> {
        let a = self.anchor.filter(|_| !self.own_caret().is_apart())?;
        (self.column_mode && a.line != self.caret.line).then(|| crate::column::Block::new(&self.document, a, self.caret))
    }

    pub fn has_selection(&self) -> bool {
        self.block().map_or_else(|| self.selection().is_some(), |b| b.left != b.right)
    }

    /// The selection in characters, or the caret.
    pub fn selected_range(&self) -> (usize, usize) {
        self.selected_chars()
    }

    pub fn selected_text(&self) -> Option<String> {
        if !self.secondary.is_empty() && self.has_selection() {
            return Some(self.multi_text());
        }
        if let Some(block) = self.block() {
            return (block.left != block.right).then(|| block.copy(&self.document));
        }
        let (start, end) = self.selection()?;
        Some(self.document.text(self.char_index(start), self.char_index(end)))
    }

    /// PopupFactoryImpl.guessBestPopupLocation places lists under the caret,
    /// falling back to a point inside the viewport when the caret is off screen.
    pub fn popup_position(&self, cx: &App) -> Point<Pixels> {
        let bounds = self.painted.get();
        let metrics = self.metrics(cx);
        let left = self.content_left(cx);
        let width = bounds.size.width - px(self.gutter(cx).width);
        let view = self.projection(cx);
        let caret = self.shown_caret(view.as_deref());
        // `visualPositionToXY`, in whole pixels.
        let in_tab = self.in_tab() as f32 * metrics.space_width;
        let x = self.text_x(cx) + px((self.x_of_shown(caret, cx) + in_tab).trunc()) - self.scroll.x;
        let y = metrics.line_height_px() * (caret.line + 1) as f32 - self.scroll.y;
        if x < left || x >= left + width || y < px(0.) || y - metrics.line_height_px() >= bounds.size.height {
            return bounds.origin + point(left + width / 3., bounds.size.height / 2.);
        }
        bounds.origin + point(x, y)
    }

    /// The place in the window of the top of the line whose bottom is at [`Self::popup_position`].
    pub fn popup_line_top(&self, cx: &App) -> Pixels {
        self.popup_position(cx).y - self.metrics(cx).line_height_px()
    }

    /// `HintManager.showInformationHint`: above the caret.
    pub fn information_hint(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.caret_hint(EditorHint::new(text, HintPosition::Above), cx);
    }

    /// `HintManager.showInformationHint` of a component made elsewhere.
    pub fn caret_hint(&mut self, hint: EditorHint, cx: &mut Context<Self>) {
        self.scroll_to_caret(cx);
        self.show_hint(hint, self.caret_offset(), cx);
    }

    /// `HintManager.showErrorHint`.
    pub fn error_hint(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_hint(EditorHint::new(text, HintPosition::Above).error(), self.caret_offset(), cx);
    }

    /// `HintManagerImpl.showEditorHint` with `HIDE_BY_ANY_KEY`, at the character `offset`.
    pub(crate) fn show_hint(&mut self, hint: EditorHint, offset: usize, cx: &mut Context<Self>) {
        self.show_hint_at(hint, HintPlace::Character(offset), cx);
    }

    /// `FileInEditorProcessor.showHint`: under the caret, or in the middle of the view's edge that it is beyond.
    pub fn hint_under_caret(&mut self, mut hint: EditorHint, cx: &mut Context<Self>) {
        let bounds = self.painted.get();
        let (width, height) = (f32::from(bounds.size.width) - self.gutter(cx).width, f32::from(bounds.size.height));
        let (left, top) = (f32::from(self.scroll.x), f32::from(self.scroll.y));
        let (x, y) = self.hint_place(self.caret_offset(), cx);
        // `EditorUtil.isPrimaryCaretVisible`.
        if (left..left + width).contains(&x) && (top..top + height).contains(&y) {
            return self.show_hint(hint, self.caret_offset(), cx);
        }
        let middle = left + (width / 2.).trunc();
        let y = if y < top {
            hint.position = HintPosition::Below;
            top - self.metrics(cx).line_height as f32
        } else {
            hint.position = HintPosition::Above;
            top + height
        };
        self.show_hint_at(hint, HintPlace::Point(middle, y), cx);
    }

    /// `HintManagerImpl.showEditorHint` at a place of the editor's own, from its top left.
    pub fn show_hint_in_view(&mut self, hint: EditorHint, place: Point<Pixels>, cx: &mut Context<Self>) {
        self.show_hint_at(hint, HintPlace::View(place), cx);
    }

    fn show_hint_at(&mut self, hint: EditorHint, place: HintPlace, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let keys = on_any_key(cx, move |_, cx| {
            this.update(cx, |this, cx| {
                this.hide_hint(cx);
                // The key's own action still knows that the hint was there.
                this.hint_hidden = true;
                let this = cx.weak_entity();
                cx.defer(move |cx| _ = this.update(cx, |this, _| this.hint_hidden = false));
            })
            .ok();
        });
        self.hint = Some(ShownHint { hint, place, _keys: keys });
        cx.notify();
    }

    fn hide_hint(&mut self, cx: &mut Context<Self>) {
        if self.hint.take().is_some() {
            cx.notify();
        }
    }

    /// The top left of the character at `offset` in the text, where a hint for it points (`visualPositionToXY`, in whole
    /// pixels).
    fn hint_place(&self, offset: usize, cx: &App) -> (f32, f32) {
        let metrics = self.metrics(cx);
        let view = self.projection(cx);
        let position = self.position_of(offset.min(self.document.len_chars()));
        let position = view.as_ref().map_or(position, |p| p.visual(position));
        (self.x_of_shown(position, cx).trunc(), (position.line as i32 * metrics.line_height) as f32)
    }

    fn render_hint(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let ShownHint { hint, place, .. } = self.hint.as_ref()?;
        let hint = hint.clone();
        let text = point(self.text_x(cx), px(0.)) - self.scroll;
        let in_text = |(x, y): (f32, f32)| text + point(px(x), px(y));
        let place = match *place {
            HintPlace::Character(offset) => in_text(self.hint_place(offset, cx)),
            HintPlace::InLine { offset, x } => in_text((x, self.hint_place(offset, cx).1)),
            HintPlace::Point(x, y) => in_text((x, y)),
            HintPlace::View(place) => place,
        };
        let line_height = self.metrics(cx).line_height as f32;
        let this = cx.weak_entity();
        Some(jolt_ui::size_aware::with_allocation(move |bounds, window, cx| {
            let line = bounds.origin + place;
            let line = (f32::from(line.x), f32::from(line.y));
            let hide = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.hide_hint(cx)).ok();
            };
            hint.render(line, line_height, hide, window, cx)
        }))
    }

    /// The selected range, start before end, if anything is selected.
    pub fn selection(&self) -> Option<(Position, Position)> {
        let own = self.own_caret();
        own.selects().then(|| own.selection())
    }

    /// Moves the caret, extending the selection from where it was or dropping it.
    fn set_caret(&mut self, target: Position, extend: bool, cx: &mut Context<Self>) {
        if extend {
            // From the end that stays, though the caret was elsewhere.
            let own = self.own_caret();
            self.put_own_caret(own.pair().into());
            self.anchor = Some(own.lead);
            self.move_caret(target, cx);
            if self.sticky_start.is_some() {
                self.put_own_caret((own.lead, self.caret).into());
            }
            return;
        }
        // `CaretImpl.removeSelection` does nothing while it sticks.
        if self.sticky_start.is_none() {
            self.anchor = None;
        }
        self.move_caret(target, cx);
    }

    /// The text position under a window point.
    fn position_at(&self, point: Point<Pixels>, window: &Window, cx: &App) -> Position {
        self.place_in_text(self.spot_under(point, false, window, cx))
    }

    fn place_in_text(&self, spot: caret_moves::Spot) -> Position {
        if self.column_mode { spot.place } else { self.in_text(spot.place) }
    }

    /// Where a click at a window point puts the caret (`EditorImpl.getTargetPosition`).
    fn place_under(&self, point: Point<Pixels>, window: &Window, cx: &App) -> caret_moves::Spot {
        self.spot_under(point, self.has_block_caret(cx), window, cx)
    }

    fn spot_under(&self, point: Point<Pixels>, on_character: bool, window: &Window, cx: &App) -> caret_moves::Spot {
        let metrics = self.metrics(cx);
        let bounds = self.painted.get();
        let gutter = self.gutter(cx);
        let projection = self.projection(cx);
        let doc = projection.as_ref().map_or(&self.document, |p| &p.doc);
        let y = point.y - bounds.origin.y + self.scroll.y;
        let line = ((y / metrics.line_height_px()).floor().max(0.) as usize).min(doc.line_count() - 1);
        // `yToVisualLine`: what is above a line belongs to it.
        let line = projection.as_ref().map_or(line, |view| view.text_row(line));
        let x = point.x - self.text_left(bounds, &gutter, cx) + self.scroll.x;
        let freedom = caret_moves::Freedom { on_character, ..self.freedom_in_row(line, cx) };
        let spot = self.free_spot_in_row(line, x, freedom, window, cx);
        caret_moves::Spot { place: projection.map_or(spot.place, |view| view.logical(spot.place)), ..spot }
    }

    fn on_right_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::MousePressed);
        if self.embedded.is_some() {
            return;
        }
        let position = event.position;
        let spot = self.place_under(position, window, cx);
        let target = self.place_in_text(spot);
        window.focus(&self.focus_handle, cx);
        if self.annotation_popup(position, cx) {
            // Its menu shows.
        } else if self.gutter_area(position, cx).is_some() {
            let bookmark = self.bookmark_under(position, cx);
            cx.emit(EditorEvent::GutterPopup { position, line: bookmark.unwrap_or(target.line), bookmark: bookmark.is_some() });
        } else if self.press_lens(event, cx) {
            // Its menu comes when the button is released.
        } else {
            // EditorUtil.isCaretInsideSelection includes both endpoints. Keep the selection
            // there so the popup's cut/copy/paste actions operate on the whole range.
            if !self.is_press_on_lenses(position, cx)
                && !self.block().map_or_else(
                    || self.selection().is_some_and(|(a, b)| a <= target && target <= b),
                    |block| block.contains(&self.document, target),
                )
            {
                self.desired_x = None;
                self.without_scrolling(|this| this.set_caret(spot.place, false, cx));
                self.put_beside(spot);
            }
            cx.emit(EditorEvent::ContentPopup { position });
        }
        cx.stop_propagation();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (from, selected) = (self.saved_place(cx), self.has_selection());
        self.press_unchanged(event.position);
        self.hide_fragment_by_key(cx);
        self.mouse_pressed(event, window, cx);
        self.watch_selection(event.click_count == 2, window, cx);
        // `processMousePressed`: a click that only moves the caret is a navigation.
        if event.button != MouseButton::Right && !selected && !self.has_selection() {
            self.navigated(from, cx);
        }
    }

    fn mouse_pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::MousePressed);
        self.start_command();
        window.focus(&self.focus_handle, cx);
        // A click on a VCS marker (`LineStatusMarkerRendererWithPopup.doAction`) shows its popup under the clicked line
        // (`LineStatusMarkerPopupService.showPopupAt` with the mouse position), or goes to the first of several changes.
        let changes = if event.click_count == 1 { self.line_status_under(event.position, cx) } else { Vec::new() };
        if let Some(&range) = changes.first() {
            let bounds = self.painted.get();
            let line_height = self.metrics(cx).line_height_px();
            // A click right where a line begins shows it there, over the line.
            let row = ((event.position.y - bounds.origin.y + self.scroll.y).floor() / line_height).ceil();
            let y = bounds.origin.y + line_height * row - self.scroll.y;
            let anchor = point(self.line_status_anchor_x(cx), y);
            cx.emit(EditorEvent::LineStatusPopup { range, anchor: (changes.len() == 1).then_some(anchor) });
            return;
        }
        if self.press_hint(event, window, cx) || self.press_lens(event, cx) || self.is_press_on_lenses(event.position, cx) {
            return;
        }
        if event.button == MouseButton::Left {
            self.press_placeholder(event.position, window, cx);
            self.press_console(event.position);
        }
        self.press_link(event, window, cx);
        let spot = self.place_under(event.position, window, cx);
        let position = self.place_in_text(spot);
        self.whole_occurrence = false;
        self.wrap_occurrence = false;
        if self.press_carets(event, window, cx) {
            return;
        }
        self.gutter_press = None;
        let area = self.gutter_area(event.position, cx);
        if area.is_some_and(|area| self.press_gutter(area, event, cx)) {
            return;
        }
        let position = if area.is_some() { self.line_start_at(event.position.y, cx) } else { position };
        self.secondary.clear();
        self.desired_x = None;
        if self.keep_selection(event, position, window, cx) {
            return;
        }
        // `processMousePressed`: Shift with another key doesn't extend the selection.
        let gpui::Modifiers { shift, control, alt, platform, .. } = event.modifiers;
        let extend = shift && !control && !alt && !platform;
        // Words and lines are selected with the left button only, and not with Shift.
        match if event.button == MouseButton::Left && !extend { event.click_count } else { 1 } {
            // A double click selects the word (`SelectWordUtil`), a triple click the line with its
            // break (`selectLineAtCaret`); dragging then extends by words or lines.
            2 => {
                let (start, end) = self.clicked_word(position, cx);
                self.anchor = Some(start);
                self.without_scrolling(|this| this.move_caret(end, cx));
                self.drag = Some(Granularity::Word(start, end));
                self.clicked_selection = Some(((start, end), std::time::Instant::now()));
            }
            // More clicks leave the line selected.
            3.. => self.select_clicked_line(spot, cx),
            _ => {
                if extend {
                    let lead = self.lead_for_click(position);
                    self.anchor = Some(lead);
                } else {
                    self.clicked_selection = None;
                }
                let place = if area.is_some() { position } else { spot.place };
                self.without_scrolling(|this| this.set_caret(place, extend, cx));
                self.beside_wrap = self.wrapped_end_at(event.position, cx).map(|end| (self.caret, end));
                self.put_beside(spot);
                self.drag = Some(Granularity::Character);
            }
        }
    }

    /// Extends the selection being dragged to `position`.
    fn select_to(&mut self, place: Position, cx: &mut Context<Self>) {
        let Some(granularity) = self.drag else { return };
        let position = self.in_text(place);
        match granularity {
            Granularity::Character => {
                self.anchor.get_or_insert(self.caret);
                self.move_caret(place, cx);
                self.merge_carets();
            }
            Granularity::Word(start, end) => {
                let (word_start, word_end) = self.clicked_word(position, cx);
                if position < start {
                    self.anchor = Some(end);
                    self.move_caret(word_start, cx);
                } else {
                    self.anchor = Some(start);
                    self.move_caret(word_end.max(end), cx);
                }
            }
            Granularity::Line(line) => {
                let (first, last) = (line.min(position.line), line.max(position.line));
                let (start, _) = self.line_range(first);
                let (_, end) = self.line_range(last);
                if position.line < line {
                    self.anchor = Some(self.line_range(line).1);
                    self.move_caret(start, cx);
                } else {
                    self.anchor = Some(start);
                    self.move_caret(end, cx);
                }
            }
        }
    }

    /// The run of characters of one kind around `position`: identifier characters, white space,
    /// or a single other character (`SelectWordUtil` without language rules).
    fn word_at(&self, position: Position) -> (Position, Position) {
        let position = self.in_text(position);
        let line = position.line;
        let len = self.document.line_len(line);
        let at = |column: usize| self.document.char_at(line, column).map(char_class);
        // `getWordSelectionRange`: at a word's end, that word.
        let before = position.column.checked_sub(1).and_then(at);
        let own = at(position.column).filter(|class| *class == CharClass::Identifier || before != Some(CharClass::Identifier));
        let Some(class) = own.or(before) else {
            return (position, position);
        };
        let column = if own.is_some() { position.column } else { position.column - 1 };
        if class == CharClass::Other {
            return (Position { line, column }, Position { line, column: column + 1 });
        }
        let mut start = column;
        while start > 0 && at(start - 1) == Some(class) {
            start -= 1;
        }
        let mut end = column + 1;
        while end < len && at(end) == Some(class) {
            end += 1;
        }
        (Position { line, column: start }, Position { line, column: end })
    }

    /// The hump of a "CamelHumps" name at `position`, or the whole word.
    fn hump_at(&self, position: Position) -> (Position, Position) {
        let (start, end) = self.word_at(position);
        let line = position.line;
        let (from, to) = jolt_ui::words::hump_at(|i| self.document.char_at(line, i), start.column, end.column, position.column);
        (Position { line, column: from }, Position { line, column: to })
    }

    /// What a double click selects.
    fn clicked_word(&self, position: Position, cx: &App) -> (Position, Position) {
        let settings = crate::SmartKeysSettings::get(cx);
        if settings.camel_words && settings.camel_double_click {
            return self.hump_at(position);
        }
        let mut word = self.word_at(position);
        let line = position.line;
        let is_name = |column: usize| {
            let char = self.document.char_at(line, column);
            char.is_some_and(|char| char == '-' || char_class(char) == CharClass::Identifier)
        };
        let offset = self.document.rope().char_to_byte(self.char_index(word.0));
        if settings.tags.whole_css_names
            && is_name(word.0.column)
            && self.document.syntax().is_some_and(|syntax| syntax.is_css_name(self.document.rope(), offset))
        {
            while word.0.column > 0 && is_name(word.0.column - 1) {
                word.0.column -= 1;
            }
            while is_name(word.1.column) {
                word.1.column += 1;
            }
        }
        word
    }

    /// A line with its line break and the lines that folded text joins to it: from their start to the next line's start, or the
    /// text's end (`EditorUtil.calcCaretLineRange`).
    fn line_range(&self, line: usize) -> (Position, Position) {
        let (first, line) = self.layout.folds.joined_lines(&self.document, (line, line));
        let last = self.document.line_count() - 1;
        let end =
            if line < last { Position { line: line + 1, column: 0 } } else { Position { line, column: self.document.line_len(line) } };
        (Position { line: first, column: 0 }, end)
    }

    /// The words of some lines and the ones beside them.
    fn word_moves(&self, lines: std::ops::Range<usize>, cx: &App) -> jolt_ui::words::WordMoves<impl Fn(usize) -> Option<char>> {
        let rope = self.document.rope();
        let end = (lines.end + 1).min(self.document.line_count()) - 1;
        let lines = self.document.char_index(lines.start.saturating_sub(1), 0)..self.document.char_index(end, self.document.line_len(end));
        jolt_ui::words::WordMoves {
            literals: self.document.literals(lines).into_iter().map(|(range, _)| range).collect(),
            at: |offset| rope.get_char(offset),
            camel: crate::word_settings(cx).camel != self.other_humps,
            tokens: if self.document.syntax().is_some() { jolt_ui::words::Tokens::Code } else { jolt_ui::words::Tokens::Brackets },
        }
    }

    /// `EditorActionUtil.moveCaretToNextWord`, to where the settings have it stop.
    fn next_word(&self, from: Position, cx: &App) -> Position {
        let settings = crate::word_settings(cx);
        let (doc, offset) = (&self.document, self.char_index(from));
        let (word, line) = (settings.word_stops.forward(), settings.line_stops.forward());
        // `getNextLineStopOffset`.
        let end = |line: usize| doc.char_index(line, doc.line_len(line));
        let next = from.line + 1;
        let max = match line {
            _ if next >= doc.line_count() => doc.len_chars(),
            CaretStop::End | CaretStop::Both if offset < end(from.line) => end(from.line),
            CaretStop::Start | CaretStop::Both => doc.char_index(next, 0),
            CaretStop::End => end(next),
            CaretStop::None => doc.len_chars(),
        };
        if offset == max {
            return from;
        }
        if let Some(folded) = self.layout.folds.collapsed_at(offset) {
            return self.position_of(folded.end);
        }
        let text_line = (next..doc.line_count()).find(|line| !doc.line(*line).trim().is_empty()).unwrap_or(from.line);
        let next = self.word_moves(from.line..text_line + 1, cx).next(offset, max, word);
        self.position_of(self.layout.folds.collapsed_at(next).map_or(next, |folded| folded.start))
    }

    /// `EditorActionUtil.moveCaretToPreviousWord`.
    fn previous_word(&self, from: Position, cx: &App) -> Position {
        let settings = crate::word_settings(cx);
        let (doc, offset) = (&self.document, self.char_index(from));
        let (word, line) = (settings.word_stops.backward(), settings.line_stops.backward());
        // `getPreviousLineStopOffset`.
        let min = match (line, from.line.checked_sub(1)) {
            (_, None) => 0,
            (CaretStop::Start | CaretStop::Both, _) if from.column > 0 => doc.char_index(from.line, 0),
            (CaretStop::End | CaretStop::Both, Some(before)) => doc.char_index(before, doc.line_len(before)),
            (CaretStop::Start, Some(before)) => doc.char_index(before, 0),
            (CaretStop::None, _) => 0,
        };
        if offset == min {
            return from;
        }
        if let Some(folded) = self.layout.folds.collapsed_at(offset - 1) {
            return self.position_of(folded.start);
        }
        let text_line = (0..from.line).rev().find(|line| !doc.line(*line).trim().is_empty()).unwrap_or(0);
        let previous = self.word_moves(text_line..from.line + 1, cx).previous(offset, min, word);
        let folded = self.layout.folds.collapsed_at(previous).filter(|folded| previous > folded.start);
        self.position_of(folded.map_or(previous, |folded| folded.end))
    }

    /// Where a deletion to the word's end goes (`getRangeToWordEnd`): to any stop, and the line's ends.
    fn word_end_to_delete(&self, from: Position, cx: &App) -> usize {
        let offset = self.char_index(from);
        let end = self.document.char_index(from.line, self.document.line_len(from.line));
        let next = || self.document.char_index(from.line + 1, 0);
        let max = if offset < end || from.line + 1 >= self.document.line_count() { end } else { next() };
        self.word_moves(from.line..from.line + 1, cx).next_quoted(offset, max, CaretStop::Both)
    }

    /// Where a deletion to the word's start goes (`getRangeToWordStart`).
    fn word_start_to_delete(&self, from: Position, cx: &App) -> usize {
        let offset = self.char_index(from);
        let before = || from.line.checked_sub(1).map_or(0, |line| self.document.char_index(line, self.document.line_len(line)));
        let min = if from.column > 0 { self.document.char_index(from.line, 0) } else { before() };
        self.word_moves(from.line..from.line + 1, cx).previous_quoted(offset, min, CaretStop::Start)
    }

    fn char_index(&self, position: Position) -> usize {
        self.document.char_index(position.line, position.column)
    }

    fn position_of(&self, char_index: usize) -> Position {
        let (line, column) = self.document.position_of(char_index);
        Position { line, column }
    }

    /// The selection as character indexes, or the caret.
    fn selected_chars(&self) -> (usize, usize) {
        match self.selection() {
            Some((start, end)) => (self.char_index(start), self.char_index(end)),
            None => {
                let caret = self.char_index(self.caret);
                (caret, caret)
            }
        }
    }

    /// Replaces characters `start..end` with `text`, leaving the caret after it.
    fn edit(&mut self, start: usize, end: usize, text: &str, typing: bool, cx: &mut Context<Self>) {
        self.edit_with_caret(start, end, text.to_owned(), typing, None, cx);
    }

    fn replace_lines(&mut self, change: crate::line_actions::Replacement, cx: &mut Context<Self>) {
        let crate::line_actions::Replacement { start, end, text, after } = change;
        self.edit_with_caret(start, end, text, false, Some(after), cx);
    }

    fn edit_with_caret(
        &mut self,
        start: usize,
        end: usize,
        inserted: String,
        typing: bool,
        after: Option<CaretState>,
        cx: &mut Context<Self>,
    ) {
        if self.refuses_edit(cx) {
            return;
        }
        self.end_command();
        let (start, end, inserted) = self.document.with_whole_breaks((start, end), inserted);
        self.leave_renaming(start, end, cx);
        let removed = self.document.text(start, end);
        if removed == inserted
            && let Some(after) = after
        {
            return self.move_to(after, cx);
        }
        self.before_template_edit(start, end, typing, cx);
        self.before_tag_name_edit(start, end, &inserted, cx);
        let (length_removed, length_inserted) = (removed.chars().count(), inserted.chars().count());
        let edit = Edit {
            extra_before: self.other_carets(),
            extra_after: vec![],
            start,
            removed,
            inserted,
            caret_before: self.own_caret(),
            after,
            typing,
            name: self.command_name.clone().flatten(),
            command: None,
            transparent: self.joins_step.take().is_some_and(|step| step > 0 && step == self.undo.len()) && !typing,
            unseen: self.unseen,
            asks: false,
        };
        let goes_on = typing && self.is_still_typing(edit.caret_before);
        // A line break that came with typing.
        let edit = Edit { transparent: edit.transparent || goes_on && self.undo.last().is_some_and(|step| step.transparent), ..edit };
        self.apply(start, end, &edit.inserted, after, cx);
        match self.undo.last_mut() {
            // Consecutive typing is one undo step, between a pair too.
            Some(last)
                if goes_on
                    && last.extra_after.is_empty()
                    && (edit.removed.is_empty() || self.overwriting && start == last.start + last.inserted.chars().count())
                    && !edit.inserted.contains('\n')
                    && (last.start..=last.start + last.inserted.chars().count()).contains(&start) =>
            {
                let at = last.inserted.char_indices().nth(start - last.start).map_or(last.inserted.len(), |(at, _)| at);
                last.inserted.insert_str(at, &edit.inserted);
                last.removed += &edit.removed;
            }
            _ => self.undo.push(edit),
        }
        self.typing_ended = false;
        self.text_changed_by_command(cx);
        self.redo.clear();
        self.repeat_name(cx);
        self.repeat_tag_name(start, length_removed, length_inserted, typing, cx);
        self.after_template_edit(cx);
    }

    /// Inserts typed text in place of the range or the selection, at every caret.
    fn replace_typed(&mut self, range: Option<std::ops::Range<usize>>, text: &str, cx: &mut Context<Self>) {
        if range.is_none() && self.marked.is_none() {
            self.fill_virtual_space(true, cx);
        }
        if range.is_none() && self.overwriting {
            return self.overwrite(text, cx);
        }
        let mut characters = text.chars();
        if range.is_none()
            && let (Some(character), None) = (characters.next(), characters.next())
            && self.type_smartly(character, cx)
        {
            return;
        }
        self.replace_plainly(range, text, cx);
        if text == " " {
            self.renumber_started_list(cx);
        }
    }

    /// Inserts typed text as it is, without quotes and brackets that go with it.
    fn replace_plainly(&mut self, range: Option<std::ops::Range<usize>>, text: &str, cx: &mut Context<Self>) {
        if range.is_none() && !self.secondary.is_empty() {
            return self.many_edit("type", text, cx);
        }
        if self.marked.is_none()
            && range.is_none()
            && let Some(block) = self.block()
        {
            return self.replace_lines(block.replace(&self.document, text, false, false), cx);
        }
        let (start, end) = match range {
            Some(range) => (self.document.utf16_to_char(range.start), self.document.utf16_to_char(range.end)),
            None => self.marked.unwrap_or_else(|| self.selected_chars()),
        };
        self.marked = None;
        self.edit(start, end, text, true, cx);
    }

    fn apply(&mut self, start: usize, end: usize, text: &str, after: Option<CaretState>, cx: &mut Context<Self>) {
        self.secondary.clear();
        self.apart.clear();
        self.in_tab = None;
        self.sticky_start = None;
        let (edit_start, edit_end) = (self.position_of(start), self.position_of(end));
        let (first_line, last_line) = (edit_start.line, edit_end.line);
        self.whole_occurrence = false;
        self.wrap_occurrence = false;
        // `EditorImpl.changedUpdate` sets `MOUSE_SELECTION_STATE_NONE`.
        self.clicked_selection = None;
        // `CaretImpl.updateCachedState`: nor does a caret know its column from before.
        self.caret_memory.clear();
        let deletes = text.is_empty() && start < end && (start..=end).contains(&self.caret_offset());
        let hints_beside = (self.count_hints(start), self.count_hints(end));
        self.move_inlay_hints(start, end, text.chars().count());
        self.move_code_lenses(start, end, text.chars().count());
        self.gaps.edit(start, end, text.chars().count());
        self.layout.edit(start, end, text);
        self.tab_outs_changed(start, end, text.chars().count());
        self.folds_changed(self.document.rope().clone(), start, end, text.chars().count());
        let replaced = self.document.text(start, end);
        std::sync::Arc::make_mut(&mut self.document).replace(start, end, text);
        let hints = self.hint_widths(cx);
        let (above, gaps) = (self.lens_places(), self.gaps.places());
        let beside = projection::Beside { hints: &hints, above: &above, gaps: &gaps, below: self.gaps.below() };
        self.layout.rewrap(&self.document, start, end, text, projection::wrap_indent(cx), beside);
        let inserted_lines = text.matches('\n').count();
        self.wrap_if_very_long_now(first_line..first_line + inserted_lines + 1, cx);
        self.changed_lines.changed(first_line, last_line, inserted_lines);
        if let Some(ranges) = &mut self.line_status {
            *ranges = Rc::new(crate::line_status::follow_edit(ranges, first_line, last_line, inserted_lines));
        }
        let parts = crate::range_marker::ChangeParts::between(start, &replaced, text);
        let change = crate::DocumentChange {
            parts,
            start: edit_start,
            end: edit_end,
            inserted_lines,
            range: start..end,
            inserted: text.chars().count(),
            text: text.into(),
        };
        // `myStartSessionSelectionMarker` and `myStartSessionCaretMarker` follow the text.
        let follow = |offset: usize| {
            if offset >= end { offset - (end - start) + text.chars().count() } else { offset.min(start) }
        };
        self.search_start.caret = self.search_start.caret.map(|caret| caret.moved(follow));
        self.range_markers.follow(&change);
        // `updateExcluded`.
        self.excluded = moved_ranges(&self.excluded, &change);
        self.move_diagnostics(&change);
        self.move_names(&change);
        self.move_links(&change);
        self.occurrences.follow(&change);
        self.expanded_from = None;
        self.close_link(cx);
        self.preview_text_changed(start, end - start, change.inserted);
        self.templates_changed(start, end, change.inserted);
        self.renaming_changed(start, end, change.inserted);
        self.choice_changed(&change, cx);
        self.value_changed(&change, cx);
        self.parameters.text_changed = true;
        cx.emit(EditorEvent::DocumentChanged(change));
        if let Some(annotation) = self.annotation.as_mut() {
            annotation.edit(first_line, last_line, inserted_lines);
        }
        self.leave_annotation(cx);
        // Scroll once to the final caret. A whole-document sort must not scroll to EOF
        // or make the find bar choose a match there before following the moved line.
        let after = after.unwrap_or_else(|| CaretState::at(self.position_of(start + text.chars().count())));
        self.desired_x = None;
        self.move_to(after, cx);
        if deletes && self.caret_offset() == start {
            self.side_after_deletion(hints_beside.0, hints_beside.1);
        }
        // The find bar's results follow the text (`LivePreviewController` document listener).
        self.find_again();
        if let Some(state) = self.search.as_mut() {
            let matches = std::mem::take(&mut state.matches);
            let current = self.cursor_for(&matches);
            let state = self.search.as_mut().expect("still searching");
            state.matches = matches;
            state.current = current;
        }
    }

    /// Runs an editor action (`PerformAction` with one of [`ACTIONS`]).
    // Plain text selection ranges. Language-specific ranges belong to the language server.
    /// Extend and Shrink Selection, at every caret.
    fn expand_selection(&mut self, shrink: bool, cx: &mut Context<Self>) {
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        self.block_to_carets();
        let settings = crate::SmartKeysSettings::get(cx);
        let grown = |state: CaretState| {
            let caret = self.char_index(state.caret);
            let (start, end) = state.moved(|place| self.char_index(place)).selection();
            let next = if !shrink {
                crate::extend_selection::extended(&self.document, caret, start..end, &settings)
            } else {
                crate::extend_selection::shrunk(&self.document, caret, start..end, &settings).unwrap_or(caret..caret)
            };
            let next = self.layout.folds.whole(next);
            // Neither the caret nor the view moves.
            CaretState::selecting((self.position_of(next.start), self.position_of(next.end)), state.caret)
        };
        let carets: Vec<_> = self.carets().into_iter().map(grown).collect();
        let primary = carets.len() - 1;
        self.put_carets(carets, primary);
        self.merge_carets();
        self.restart_blink(cx);
        cx.notify();
    }

    pub(crate) fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // `ShowPopupMenuAction`: as a press of the right button in the caret's line, just above where its popups go.
        if action.id == jolt_ui::SHOW_CONTEXT_MENU && self.embedded.is_none() {
            let position = self.popup_position(cx) - point(px(0.), px(1.));
            let press = MouseDownEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() };
            return self.on_right_mouse_down(&press, window, cx);
        }
        if self.perform_in_markdown(&action.id, window, cx) {
            return;
        }
        self.cancel_automatic_parameters();
        // These two look at what is shown.
        if !matches!(&*action.id, "EditorEscape" | "EditorContextInfo") {
            self.hide_fragment_by_key(cx);
        }
        // Each `EditorAction` runs in a command (`EditorActionHandler.executeInCommand`).
        if action.id.starts_with("Editor") || matches!(&*action.id, "$SelectAll" | "$Copy") {
            self.start_command();
        } else {
            self.end_command();
        }
        let name = undoing::name_of_action(&action.id, cx);
        self.in_named_command(name, |this| this.perform_in_command(action, window, cx));
    }

    fn perform_in_command(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_waits(action, window, cx) {
            return;
        }
        if action.id == "ParameterInfo" {
            return self.ask_for_parameters(Duration::ZERO, window, cx);
        }
        match self.completion_action(&action.id, window, cx) {
            completion::Handled::Yes => {}
            completion::Handled::Follow => {
                self.guard_completion(true);
                self.perform_and_note(action, window, cx);
                self.guard_completion(false);
                self.follow_completion(action.id == "EditorBackSpace", window, cx);
            }
            completion::Handled::No => {
                // `EscapeHandler` of a template, then of the hints.
                if !self.expanding_action(&action.id, window, cx)
                    && !self.renaming_action(&action.id, window, cx)
                    && !self.template_action(&action.id, cx)
                    && !(action.id == "EditorEscape"
                        && (self.hide_parameters(cx) | self.hide_fragment_by_key(cx) || self.escape_selection_toolbar(cx)))
                {
                    self.perform_and_note(action, window, cx);
                }
            }
        }
    }

    fn perform_and_note(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let from = declarations::is_navigation(&action.id).then(|| self.saved_place(cx));
        self.joining_group(&action.id, |this| this.perform_action(action, window, cx));
        if let Some(from) = from {
            self.navigated(from, cx);
        }
    }

    fn perform_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let id = action.id.as_ref();
        self.mark_ranges(Vec::new(), cx);
        self.forget_clones(id);
        if matches!(id, "EditorSelectWord" | "EditorUnSelectWord") {
            self.expand_selection(id == "EditorUnSelectWord", cx);
            return;
        }
        if id.contains("InDifferentHumpsMode") {
            self.other_humps = true;
            self.perform_action(&PerformAction { id: id.replace("InDifferentHumpsMode", "").into() }, window, cx);
            self.other_humps = false;
            return;
        }
        if id == "EditorEnter" && self.open_console_link(self.caret_offset(), cx) {
            return;
        }
        let (base, extend) = match id.strip_suffix("WithSelection") {
            Some(base) => (base, true),
            None => (id, false),
        };
        self.finish_glide();
        // `runWithAnimationDisabled` in `MoveCaretLeftOrRightHandler`, `MoveCaretUpOrDownHandler` and
        // `BackspaceAction`; `moveCaretToTextStart` and `moveCaretToTextEnd`.
        if matches!(
            base,
            "EditorLeft" | "EditorRight" | "EditorUp" | "EditorDown" | "EditorBackSpace" | "EditorTextStart" | "EditorTextEnd"
        ) {
            self.scroll_at_once();
        }
        // One line: the actions that would leave it, or add one, are the component's
        // (`EnterAction`, `MoveCaretUpOrDownHandler`, `PageUpAction`, `TabAction` and the others
        // disabled in one-line mode).
        let leaves_line = matches!(
            base,
            "EditorEnter"
                | "EditorUp"
                | "EditorDown"
                | "EditorPageUp"
                | "EditorPageDown"
                | "EditorTab"
                | "EditorIndentSelection"
                | "EditorUnindentSelection"
                | "EditorToggleColumnMode"
                | "EditorDeleteLine"
                | "EditorStartNewLine"
                | "EditorCompleteStatement"
        ) || base == "EditorDuplicate" && self.selection().is_none();
        if self.one_line && leaves_line {
            cx.propagate();
            return;
        }
        if self.embedded.is_none() && self.move_each_caret(base, action, window, cx) {
            return;
        }
        if !extend && self.move_sticking(base, action, window, cx) {
            return;
        }
        if self.overwriting && self.go_to_next_line(base, cx) {
            return;
        }
        if id == base && !self.for_each_caret && self.delete_past_end(base, cx) {
            return;
        }
        let formats = base == "EditorEnter" && !self.for_each_caret && self.can_format_typed();
        if id == base && (!self.for_each_caret || base == "EditorLineEnd") && self.smart_action(base, cx) {
            if formats {
                self.format_typed('\n', window, cx);
            }
            return;
        }
        // `calcVisualLineIncrement`: the line a page's height away.
        let page = {
            let bounds = self.painted.get();
            ((bounds.size.height / self.metrics(cx).line_height_px()).ceil() as usize).max(1)
        };
        let moves = matches!(base, "EditorLeft" | "EditorRight" | "EditorUp" | "EditorDown" | "EditorPageUp" | "EditorPageDown");
        if extend
            && moves
            && !self.column_mode
            && let Some(from) = Some(self.own_caret()).filter(|own| own.selects())
        {
            let view = self.projection(cx);
            let rows = view.as_ref().map_or(self.document.line_count(), |view| view.doc.line_count());
            let down = match base {
                "EditorDown" => 1,
                "EditorPageDown" => page,
                _ => 0,
            };
            let up = match base {
                "EditorUp" => 1,
                "EditorPageUp" => page,
                _ => 0,
            };
            let row = self.shown_caret(view.as_deref()).line;
            let edge = if row < up { Some(0) } else { (down > 0 && row + down >= rows).then_some(self.document.len_chars()) };
            self.anchor = None;
            self.perform_action(action, window, cx);
            return self.select_from(from, edge);
        }
        // `MoveCaretUpOrDownHandler`: from the selection's end down, and from its start up, in that place's column.
        if !extend
            && !self.column_mode
            && matches!(base, "EditorUp" | "EditorDown")
            && let Some((start, end)) = self.selection()
        {
            self.caret = if base == "EditorUp" { start } else { end };
            self.desired_x = None;
            self.beside_wrap = None;
        }
        let Position { line, column } = self.caret;
        let last_line = self.document.line_count() - 1;
        if !matches!(base, "SelectNextOccurrence" | "SelectAllOccurrences" | "UnselectPreviousOccurrence" | "FindNext" | "FindPrevious") {
            self.whole_occurrence = false;
            self.wrap_occurrence = false;
        }
        if let Some(action) = navigation::NAVIGATION.into_iter().chain(navigation::USAGES).find(|action| *action == id) {
            if self.embedded.is_some() || self.one_line {
                return cx.propagate();
            }
            // `navigateToLookupItem`: a suggestion's declaration isn't known.
            if self.completion_state().is_none() {
                self.go(action, window, cx);
            }
            return;
        }
        if let Some(action) = renaming::REFACTORINGS.into_iter().find(|action| *action == id) {
            if self.embedded.is_some() || self.one_line {
                return cx.propagate();
            }
            return self.refactor(action, window, cx);
        }
        if self.embedded.is_none() && self.view_action(base, window, cx) {
            return;
        }
        if self.embedded.is_none() && self.toggle_decoration(id, cx) {
            return;
        }
        match base {
            "MethodDown" | "MethodUp" if self.embedded.is_none() => return self.go_to_declaration(base == "MethodDown", cx),
            "EditorMatchBrace" => return self.match_brace(cx),
            "EditorContextInfo" if self.embedded.is_none() && !self.one_line => return self.show_context_info(window, cx),
            "EditorCodeBlockStart" | "EditorCodeBlockEnd" => {
                self.secondary.clear();
                return self.move_to_block_edge(base == "EditorCodeBlockEnd", extend, cx);
            }
            _ => {}
        }
        if base == "EditorToggleCase" && self.block().is_none_or(|block| block.left == block.right) {
            if !self.viewer {
                self.toggle_case(cx);
            }
            return;
        }
        if self.embedded.is_none() && !self.one_line && font_size::ACTIONS.contains(&id) {
            return self.font_size_action(id, window, cx);
        }
        if self.embedded.is_none() && !self.one_line && matches!(id, "HippieCompletion" | "HippieBackwardCompletion") {
            return self.expand_word(id == "HippieCompletion", cx);
        }
        if self.embedded.is_none() && self.text_action(base, extend, window, cx) {
            return;
        }
        let again = std::mem::take(&mut self.commented_lines);
        if matches!(base, "CommentByLineComment" | "CommentByBlockComment") {
            if !self.one_line && !self.viewer && self.block().is_none() {
                self.commented_lines = base == "CommentByLineComment";
                if !self.commented_lines && self.fill_virtual_space(false, cx) {
                    self.join_next_step();
                }
                self.toggle_comments(self.commented_lines, again, cx);
            }
            return;
        }
        match base {
            "EditorToggleInsertState" => return self.toggle_overwriting(cx),
            "EditorToggleStickySelection" => return self.toggle_sticky_selection(cx),
            _ => {}
        }
        // Tab with something but blanks selected indents its lines (`IndentSelectionAction.hasSuitableSelection`).
        let has_text = |&(a, b): &Span| !self.document.text(self.char_index(a), self.char_index(b)).trim().is_empty();
        let indents = match base {
            "EditorIndentLineOrSelection" | "EditorUnindentSelection" => true,
            "EditorTab" | "EditorIndentSelection" => self.block().is_none() && self.ranges().iter().any(has_text),
            _ => false,
        };
        if indents {
            if !self.one_line && !self.viewer {
                let (range, text, mut after) =
                    crate::line_actions::indent(&self.document, &self.carets(), base == "EditorUnindentSelection");
                // The change ends sticky selection.
                if self.sticky_start.is_some() {
                    after.iter_mut().for_each(|own| *own = CaretState::at(own.caret));
                }
                self.replace_and_place(range, text, after, false, cx);
            }
            return;
        }
        if base == "EditorIndentSelection" {
            return;
        }
        if base == "AutoIndentLines" {
            return self.auto_indent(cx);
        }
        if base == "EditorCompleteStatement" {
            return self.complete_statement(window, cx);
        }
        if matches!(base, "MoveStatementUp" | "MoveStatementDown" | "MoveElementLeft" | "MoveElementRight") {
            if self.embedded.is_none() {
                self.move_structure(base, cx);
            }
            return;
        }
        if self.embedded.is_none() && (self.change_lines_of_carets(base, cx) || self.multi_action(base, cx)) {
            return;
        }
        let selection = self.selection();
        if matches!(base, "MoveLineUp" | "MoveLineDown") {
            if !self.one_line
                && let Some(mut change) = crate::line_actions::transform(&self.document, self.in_text(self.caret), selection, base)
            {
                change.after = change.after.staying_as(self.own_caret());
                self.replace_lines(change, cx);
            }
            return;
        }
        if let Some(block) = self.block() {
            match base {
                "$Copy" | "CopyAsPlainText" | "CopyAsRichText" | "$Cut" if block.left == block.right => {
                    let from = self.document.char_index(block.first, 0);
                    let to = self.char_index(self.line_range(block.last).1);
                    let lines = (block.first..=block.last)
                        .map(|line| self.document.char_index(line, 0)..self.document.char_index(line, usize::MAX));
                    let rich = self.rich(&lines.collect::<Vec<_>>(), base, cx);
                    jolt_ui::clipboard::write_copied(self.document.text(from, to), Default::default(), rich, cx);
                    if base == "$Cut" {
                        self.edit(from, to, "", false, cx);
                    }
                    return;
                }
                "$Copy" | "CopyAsPlainText" | "CopyAsRichText" | "$Cut" => {
                    let rich = self.rich(&block.ranges(&self.document), base, cx);
                    jolt_ui::clipboard::write_copied(block.copy(&self.document), Default::default(), rich, cx);
                    if base == "$Cut" {
                        self.replace_lines(block.replace(&self.document, "", false, false), cx);
                    }
                    return;
                }
                _ if paste_text::pastes(base) => {
                    if let Some(text) = paste_text::text_to_paste(base, cx) {
                        self.replace_lines(block.replace(&self.document, &text, false, false), cx);
                    }
                    return;
                }
                "EditorBackSpace" | "$Delete" | "EditorDelete" => {
                    return self.replace_lines(block.replace(&self.document, "", base == "EditorBackSpace", base != "EditorBackSpace"), cx);
                }
                "EditorDuplicate" if block.left != block.right => {
                    let text = block.copy(&self.document);
                    let insertion = crate::column::Block { left: block.right, ..block };
                    return self.replace_lines(insertion.replace(&self.document, &text, false, false), cx);
                }
                "EditorDeleteToWordStart" | "EditorDeleteToWordEnd" if block.left != block.right => {
                    return self.replace_lines(block.replace(&self.document, "", false, false), cx);
                }
                "EditorTab" => {
                    return self.replace_lines(block.replace(&self.document, &self.document.tab_text(block.left), false, false), cx);
                }
                "EditorToggleCase" if block.left != block.right => {
                    let original = block.copy(&self.document);
                    let lower = original.to_lowercase();
                    let changed = if original == lower { original.to_uppercase() } else { lower };
                    return self.replace_lines(block.replace(&self.document, &changed, false, false), cx);
                }
                "EditorLeft" | "EditorRight" if !extend => {
                    let col = if base == "EditorLeft" {
                        block.left.saturating_sub(usize::from(block.left == block.right))
                    } else {
                        block.right + usize::from(block.left == block.right)
                    };
                    self.anchor = Some(crate::column::position(&self.document, self.anchor.unwrap().line, col));
                    return self.move_caret(crate::column::position(&self.document, line, col), cx);
                }
                // Materialize independent carets when a line break or a word
                // deletion makes the resulting positions non-rectangular.
                "EditorEnter" | "EditorStartNewLine" | "EditorDeleteToWordStart" | "EditorDeleteToWordEnd" | "EditorDuplicate" => {
                    let span = |line| {
                        (
                            crate::column::position(&self.document, line, block.left),
                            crate::column::position(&self.document, line, block.right),
                        )
                    };
                    self.secondary = (block.first..=block.last).filter(|i| *i != line).map(span).collect();
                    let (a, b) = span(line);
                    self.anchor = Some(a);
                    self.caret = b;
                    self.many_edit(base, "", cx);
                    return;
                }
                _ => {}
            }
        }
        if matches!(base, "EditorUp" | "EditorDown" | "EditorPageUp" | "EditorPageDown") {
            return self.move_by_rows(base, page, extend, window, cx);
        }
        // `MoveCaretLeftOrRightHandler`: a selection that the caret isn't at only goes away.
        let around = selection.filter(|(start, end)| *start <= self.caret && self.caret <= *end);
        let sideways = matches!(base, "EditorLeft" | "EditorRight") && (extend || around.is_none());
        if sideways && self.move_aside(base == "EditorRight", extend, cx) {
            return;
        }
        if !self.column_mode
            && sideways
            && let Some(i) = self.layout.across(self.caret_offset(), base == "EditorRight")
        {
            return self.set_caret(self.position_of(i), extend, cx);
        }
        if !self.column_mode && sideways && self.cross_wrap(base == "EditorRight", extend, cx) {
            return;
        }
        if sideways && !extend && self.secondary.is_empty() && self.cross_hint(base == "EditorRight", cx) {
            return;
        }
        if sideways && self.step_aside(base == "EditorRight", extend, cx) {
            return;
        }
        // Back over a character: to after the hints before it.
        if sideways && !extend && self.secondary.is_empty() && base == "EditorLeft" && column > 0 {
            self.desired_x = None;
            self.set_caret(Position { line, column: column - 1 }, false, cx);
            return self.go_past_hints();
        }
        let target = match base {
            "EditorToggleColumnMode" => {
                self.column_mode = !self.column_mode;
                if !self.column_mode {
                    if let Some(anchor) = self.anchor.as_mut() {
                        anchor.column = anchor.column.min(self.document.line_len(anchor.line));
                    }
                    self.move_caret(self.caret, cx);
                }
                cx.notify();
                return;
            }
            // Without shift, a selection collapses to its start or end.
            "EditorLeft" => match around {
                Some((start, _)) if !extend => start,
                _ if column > 0 => Position { line, column: column - 1 },
                _ if line > 0 => Position { line: line - 1, column: self.document.line_len(line - 1) },
                _ => self.caret,
            },
            "EditorRight" => match around {
                Some((_, end)) if !extend => end,
                _ if column < self.document.line_len(line) => Position { line, column: column + 1 },
                _ if line < last_line => Position { line: line + 1, column: 0 },
                _ => self.caret,
            },
            "EditorLineStart" => {
                self.desired_x = None;
                return self.move_to_line_start(extend, cx);
            }
            "EditorLineEnd" => {
                let (target, shown) = self.line_end(cx);
                self.desired_x = None;
                self.set_caret(target, extend, cx);
                if target.column == self.document.line_len(target.line) {
                    self.go_past_hints();
                }
                return self.put_beside_wrap(shown, cx);
            }
            "EditorTextStart" => Position::default(),
            // `moveCaretToTextEnd`: `ScrollType.CENTER`.
            "EditorTextEnd" => {
                self.set_caret(Position { line: last_line, column: self.document.line_len(last_line) }, extend, cx);
                return self.scroll_caret_to_center(cx);
            }
            "EditorNextWord" | "EditorPreviousWord" => {
                let next = base == "EditorNextWord";
                let target = if next { self.next_word(self.caret, cx) } else { self.previous_word(self.caret, cx) };
                // At the text's end or start the selection stays too.
                if target == self.caret {
                    return;
                }
                target
            }
            "$SelectAll" => {
                // `SelectAllAction` leaves the caret and so the view where they are; so does `SelectAllHandler`, of a template.
                if let Some(variable) = self.variable_at_caret() {
                    return self.select_around_caret(variable, cx);
                }
                let end = Position { line: last_line, column: self.document.line_len(last_line) };
                return self.select_around_caret((Position::default(), end), cx);
            }
            "$Copy" | "CopyAsPlainText" | "CopyAsRichText" | "$Cut" => return self.copy(id, cx),
            _ if paste_text::pastes(id) => return self.paste(id, cx),
            "$Undo" => {
                self.undo(cx);
                return;
            }
            "$Redo" => {
                self.redo(cx);
                return;
            }
            "$Delete" | "EditorBackSpace" | "EditorDelete" | "EditorDeleteToWordStart" | "EditorDeleteToWordEnd" => {
                let (start, end) = self.selected_chars();
                let (start, end) = if start != end {
                    (start, end)
                } else {
                    match base {
                        "EditorBackSpace" => (start.saturating_sub(1), start),
                        "$Delete" | "EditorDelete" => (start, (start + 1).min(self.document.len_chars())),
                        "EditorDeleteToWordStart" => (self.word_start_to_delete(self.caret, cx), start),
                        _ => (start, self.word_end_to_delete(self.caret, cx)),
                    }
                };
                if start != end {
                    self.edit(start, end, "", false, cx);
                }
                return;
            }
            "EditorDuplicate" => {
                let lines = self.layout.folds.joined_lines(&self.document, (line, line));
                let caret = self.in_text(self.caret);
                let caret = if selection.is_none() { crate::line_actions::at_declared_name(&self.document, caret, lines) } else { caret };
                return self.replace_lines(crate::line_actions::duplicate(&self.document, caret, selection, lines), cx);
            }
            "EditorDeleteLine" => {
                let lines = crate::line_actions::lines(self.own_caret().selection());
                let lines = self.layout.folds.joined_lines(&self.document, lines);
                let column = self.shown_column(self.caret, cx) + self.in_tab();
                self.replace_lines(crate::line_actions::delete(&self.document, lines, column), cx);
                return self.put_in_column(column, cx);
            }
            "EditorSortLines" | "EditorReverseLines" | "EditorUniqueLines" => {
                if let Some(change) = crate::line_actions::permute(&self.document, self.caret, selection, base) {
                    self.replace_lines(change, cx);
                }
                return;
            }
            "EditorEnter" => {
                // The new line keeps the indentation of the caret's line.
                let indent: String = self.document.line(line).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                let (start, end) = self.selected_chars();
                self.edit(start, end, &format!("\n{indent}"), false, cx);
                return;
            }
            "EditorTab" => {
                if self.fill_virtual_space(false, cx) {
                    self.join_next_step();
                }
                let (start, end) = self.selected_chars();
                let in_tab = if start == end { self.in_tab() } else { 0 };
                let text = self.document.tab_text(crate::column::logical(&self.document, self.position_of(start)) + in_tab);
                self.edit(start, end, &text, false, cx);
                return;
            }
            "Find" | "Replace" => {
                self.open_search(base == "Replace", window, cx);
                return;
            }
            "FindWordAtCaret" | "FindPrevWordAtCaret" if !self.one_line => {
                self.find_word_at_caret(base == "FindWordAtCaret", window, cx);
                return;
            }
            "GotoNextError" | "GotoPreviousError" if !self.one_line => {
                self.goto_diagnostic(base == "GotoNextError", window, cx);
                return;
            }
            "GotoNextElementUnderCaretUsage" | "GotoPrevElementUnderCaretUsage" if !self.one_line => {
                self.go_to_usage(base == "GotoNextElementUnderCaretUsage", cx);
                return;
            }
            // `FindUsagesInFileAction` hands over to the other (`ide.find.in.file.highlight.usages`).
            "HighlightUsagesInFile" | "FindUsagesInFile" if !self.one_line => {
                self.highlight_usages(window, cx);
                return;
            }
            "ShowErrorDescription" if !self.one_line => {
                self.show_error_description(window, cx);
                return;
            }
            "FindNext" | "FindPrevious" if !self.one_line => {
                self.find_next(base == "FindNext", window, cx);
                return;
            }
            // `EscapeHandler`: Escape closes the find bar before it clears the selection.
            "EditorEscape" if self.search_bar.is_some() => {
                self.close_search(window, cx);
                self.hide_kept(cx);
                return;
            }
            "EditorEscape" if self.hide_kept(cx) => return,
            "EditorStartNewLine" => {
                // A new line after the caret's line, keeping its indentation.
                let indent: String = self.document.line(line).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                let end = self.document.char_index(line, self.document.line_len(line));
                self.anchor = None;
                self.edit(end, end, &format!("\n{indent}"), false, cx);
                return;
            }
            // `EscapeAction.Handler.isEnabledForCaret`: a field leaves it to its dialog.
            "EditorEscape" if selection.is_some() && !(self.one_line && jolt_ui::dialog::is_modal(window, cx)) => {
                self.sticky_start = None;
                self.anchor = None;
                cx.notify();
                return;
            }
            _ => {
                cx.propagate();
                return;
            }
        };
        let _ = window;
        self.desired_x = None;
        self.set_caret(target, extend, cx);
    }

    /// Where the caret is shown.
    fn shown_caret(&self, view: Option<&projection::Projection>) -> Position {
        self.shown_at(self.caret, self.beside_wrap.filter(|(caret, _)| *caret == self.caret).map(|(_, shown)| shown), view)
    }

    /// The column that a place shows in, with tabs as wide as they are.
    fn shown_column(&self, place: Position, cx: &App) -> usize {
        match self.projection(cx) {
            Some(view) => {
                let shown = view.visual(place);
                crate::column::logical(&view.doc, shown)
            }
            None => crate::column::logical(&self.document, place),
        }
    }

    /// Where another caret is shown.
    fn shown_place(&self, caret: Span, view: Option<&projection::Projection>) -> Position {
        self.shown_at(caret.1, self.shown_beside_wrap(caret), view)
    }

    /// The carets' places in the text, with how far aside of them they are shown (`visualColumnAdjustment`, `isAtBoundary`): the
    /// others', then the caret's.
    fn caret_places(&self, view: Option<&projection::Projection>) -> Vec<(Position, usize)> {
        let beside = |caret: Span| self.shown_beside_wrap(caret).filter(|_| view.is_some()).map_or(0, |shown| shown.column + 1);
        let others = self.secondary.iter().map(|caret| (caret.1, beside(*caret) + self.columns_into_tab(*caret)));
        let own = match self.drop_caret {
            Some(at) => (at, 0),
            None => (self.caret, beside((self.caret, self.caret)) + self.past_hints() + self.in_tab()),
        };
        others.chain([own]).collect()
    }

    /// The vertical scroll bar's, with the stripe on it.
    fn bar_width(&self, cx: &App) -> Pixels {
        if self.plain_bar.is_some() { scrollbar::THICKNESS } else { error_stripe::width(cx) }
    }

    /// Where a caret is shown, given where it was put beside a wrap.
    fn shown_at(&self, caret: Position, beside_wrap: Option<Position>, view: Option<&projection::Projection>) -> Position {
        let Some(view) = view else { return caret };
        beside_wrap.filter(|shown| shown.line < view.doc.line_count() && view.place(*shown) == (caret, true)).unwrap_or(view.visual(caret))
    }

    /// Moves the caret to a place in the rows shown, which may be in the space beside a wrap.
    fn set_shown_caret(&mut self, view: &projection::Projection, shown: Position, extend: bool, cx: &mut Context<Self>) {
        let (place, beside) = view.place(shown);
        self.set_caret(place, extend, cx);
        self.put_beside_wrap(beside.then_some(shown), cx);
    }

    fn put_beside_wrap(&mut self, shown: Option<Position>, cx: &mut Context<Self>) {
        self.beside_wrap = shown.map(|shown| (self.caret, shown));
        if shown.is_some() {
            self.scroll_to_caret(cx);
        }
    }

    /// JBTabsImpl.getComponentImage uses the component's last laid-out size.
    pub fn thumbnail(&self, window: &Window, cx: &Context<Self>) -> EditorThumbnail {
        let mut size = self.painted.get().size;
        if size.width <= px(0.) || size.height <= px(0.) {
            size = gpui::size(px(500.), px(500.))
        }
        EditorThumbnail { frame: self.frame(window, cx), gutter: self.gutter(cx), size }
    }

    fn frame(&self, window: &Window, cx: &Context<Self>) -> Frame {
        self.frame_of(0..usize::MAX, window, cx)
    }

    /// The lines of the text in a view that is `height` high, and some around it.
    fn lines_near_view(&self, height: Pixels, cx: &App) -> std::ops::Range<usize> {
        let line_height = self.metrics(cx).line_height_px();
        let first = ((self.scroll.y / line_height) as usize).saturating_sub(1);
        self.lines_in_rows(first, first + (height / line_height) as usize + 3, cx)
    }

    /// The lines of the text in the rows from `first` to `last`, and all after them if those are the last ones.
    fn lines_in_rows(&self, first: usize, last: usize, cx: &App) -> std::ops::Range<usize> {
        let Some(projection) = self.projection(cx) else { return first..last + 1 };
        let rows = projection.doc.line_count();
        let line = |row: usize, column| projection.logical(Position { line: row, column }).line;
        line(first.min(rows - 1), 0)..if last < rows { line(last, usize::MAX) + 1 } else { usize::MAX }
    }

    /// A frame that needs no range highlighters but those of the lines `near`.
    fn frame_of(&self, near: std::ops::Range<usize>, window: &Window, cx: &Context<Self>) -> Frame {
        self.device_scale.set(window.scale_factor());
        let mut search = self.visible_search(cx);
        let expanded_from = self.expanded_from.as_ref().map(|from| from.range);
        let theme = cx.theme();
        let metrics = self.metrics(cx);
        let number_font_size = line_number_font_size(self.font_size.unwrap_or(theme.editor_font_size));
        let projection = self.projection(cx);
        let pos = |q| projection.as_ref().map_or(q, |p| p.visual(q));
        let span = |(a, b)| (pos(a), projection.as_ref().filter(|_| a < b).map_or_else(|| pos(b), |view| view.visual_end(b)));
        let place = |range: &std::ops::Range<usize>, folded| match projection.as_ref().and_then(|p| p.placeholder_around(range)) {
            Some(placeholder) => (folded == diagnostics::Folded::Shown).then_some((placeholder, true)),
            None => Some((span((self.position_of(range.start), self.position_of(range.end))), false)),
        };
        let folded_matches = match &projection {
            Some(projection) if projection.has_folds() => search.take_folded(|span| {
                let range = self.char_index(span.0)..self.char_index(span.1);
                Some(place(&range, diagnostics::Folded::Shown)?.0).filter(|_| projection.placeholder_around(&range).is_some())
            }),
            _ => Vec::new(),
        };
        // `EditorTextField.initOneLineMode`, `CommitMessage.getCommitMessageColorScheme`: a field has the theme's own scheme, one
        // with several lines only if the editors' doesn't suit the theme.
        let scheme = match self.embedded.is_some() && (self.one_line || !theme.scheme_suits_theme()) {
            true => theme.ui_scheme().clone(),
            false => self.scheme(cx).clone(),
        };
        let mut colors = Colors::new(theme, &scheme);
        // `EditorGutterColor.getEditorGutterBackgroundColor`.
        let background = self.background(cx);
        let own_gutter = scheme.color("EDITOR_GUTTER_BACKGROUND").map(hsla).filter(|own| *own != background);
        colors.own_gutter = own_gutter.filter(|_| self.embedded.is_none() && !self.is_distraction_free(cx));
        colors.gutter_background = colors.own_gutter.unwrap_or(background);
        // `EditorComponentImpl.paint` draws through a `Grayer`.
        if self.caret_disabled {
            colors.text = jolt_ui::color_util::grayed_text(colors.text, theme);
        }
        if self.excerpt.is_some() {
            (colors.caret_row, colors.separator, colors.right_margin, colors.line_number_on_caret_row) = (None, None, None, None);
        }
        match self.kind {
            EditorKind::Template => (colors.caret_row, colors.separator) = (None, None),
            // `DiffUtil.setEditorCodeStyle`: `setCaretRowShown(false)`; its line number keeps the caret row's color.
            EditorKind::Diff => colors.caret_row = None,
            // `setPaintBackground(false)`.
            EditorKind::Viewer | EditorKind::Sample => colors.separator = None,
            EditorKind::Console => (colors.caret_row, colors.separator) = (None, None),
            _ => {}
        }
        // `paintWhitespaceSeparator`: `shouldMinimizeCustomHeader`, in every editor.
        if crate::ViewMode::get(cx).minimal_header {
            colors.separator = None;
        }
        let outlined = self.template_outlines().into_iter();
        let templates = outlined
            .filter_map(|(range, key)| {
                let color = colors.templates[usize::from(key == "LIVE_TEMPLATE_INACTIVE_SEGMENT")]?;
                Some(([span((self.position_of(range.start), self.position_of(range.end)))], color))
            })
            .collect();
        Frame {
            sticky: false,
            // `SimpleEditorPreview.navigate`: a click on any character of a sample chooses its key.
            has_link: self.link().is_some()
                || self.is_over_hint_link()
                || self.is_over_lens()
                || self.is_over_console_link()
                || self.sample.is_some(),
            thumbnail: false,
            waves: self.waves(&near, cx),
            unnumbered: self.unnumbered_lines(&near),
            excerpt: self.excerpt,
            line_numbers: self.line_numbers,
            line_height: metrics.line_height_px(),
            projection: projection.clone(),
            wraps: self.soft_wraps(),
            source: self.document.clone(),
            hint_style: (!self.inlay_hints().is_empty()).then(|| inlay_hints::HintStyle::new(self, cx)),
            hints: self.shown_hints(cx),
            lenses: self.shown_lenses(cx),
            gaps: self.shown_gaps(cx),
            caret_past_hints: if self.drop_caret.is_some() { 0 } else { self.past_hints() },
            caret_in_tab: if self.drop_caret.is_some() { 0 } else { self.in_tab() },
            far_caret: self.far_caret.get(),
            embedded: self.embedded.clone(),
            block_caret: self.has_block_caret(cx),
            scheme,
            document: projection.as_ref().map_or_else(|| self.document.clone(), |p| p.doc.clone()),
            scroll: self.scroll,
            caret: match self.drop_caret {
                Some(at) => projection.as_ref().map_or(at, |view| view.visual(at)),
                None => self.shown_caret(projection.as_deref()),
            },
            caret_visible: !self.renderer_mode && !self.caret_disabled && jolt_ui::popup_window::has_focus(&self.focus_handle, window),
            caret_animation: self.caret_animation.clone(),
            caret_places: self.caret_places(projection.as_deref()),
            caret_width: self.caret_width,
            caret_row_in_gutter: self.renderer_mode,
            centered: self.is_distraction_free(cx),
            blinking: {
                let places = self.blinking().iter().map(|place| span((self.position_of(place.start), self.position_of(place.end))));
                (places.collect(), colors.blinking)
            },
            colors,
            font: self.font(cx).0,
            font_size: self.font(cx).1,
            bold_weight: self.bold_weight(cx),
            metrics,
            number_font_size,
            number_metrics: FontMetrics::new(&theme.editor_font_family, number_font_size, gpui::FontWeight::NORMAL, cx),
            painted: self.painted.clone(),
            line_widths: self.line_widths.clone(),
            caret_covered: self.caret_covered.clone(),
            past_end: self.past_end.clone(),
            vertical_range: self.plain_bar.as_ref().map_or_else(|| self.stripe.read(cx).range(), |bar| bar.read(cx).range()),
            horizontal_range: self.horizontal.read(cx).range(),
            entity: cx.entity(),
            focus_handle: self.focus_handle.clone(),
            secondary: self
                .secondary
                .iter()
                .map(|caret| (self.shown_place(*caret, projection.as_deref()), self.columns_into_tab(*caret)))
                .collect(),
            other_selections: self
                .other_carets()
                .into_iter()
                .filter(|caret| caret.selects())
                .map(|caret| span(caret.selection()))
                .collect(),
            block: self.block(),
            selection: self.selection().or_else(|| self.shown_selection()).map(span),
            // `EditorImpl.isEditorOwningFocus`: anything in the editor's panel, the find bar over it included.
            focused: jolt_ui::popup_window::contains_focus(&self.focus_handle, window, cx)
                || window.is_window_active() && self.search_bar.as_ref().is_some_and(|bar| bar.read(cx).is_focused(window, cx)),
            paint_selection: !self.one_line || (self.focus_handle.contains_focused(window, cx) && window.is_window_active()),
            matches: search.matches.into_iter().chain(expanded_from).map(span).collect(),
            match_fills: search.fills.into_iter().chain(expanded_from).map(span).collect(),
            selected_matches: search.selected.into_iter().map(span).collect(),
            excluded_matches: search.excluded.into_iter().map(span).collect(),
            current_match: search.current.map(span),
            templates,
            hugs: !self.column_mode && EditorSettings::get(cx).hugs_highlighting(cx),
            rounded: EditorSettings::get(cx).rounds_highlighting(cx),
            annotation: self.annotation.clone(),
            line_status: self.marked_changes(cx),
            // `VcsPreviewPanel` paints each range on its own (`paintRange`), none of them as hovered.
            marker_hover_y: self.marker_hover_y.filter(|_| self.kind != EditorKind::ChangesSample),
            mirrored: self.mirrored,
            mirrored_inset: mirrored_text_inset(cx),
            diff: self.kind == EditorKind::Diff,
            additional: self.additional(cx),
            right_margin: match self.kind {
                EditorKind::Example => usage_example::RIGHT_MARGIN,
                EditorKind::Sample => color_sample::RIGHT_MARGIN,
                _ => self.field_margin.map_or_else(|| self.document.right_margin(), |margin| margin.column),
            },
            right_margin_shown: match self.field_margin {
                Some(margin) => margin.shown,
                None if self.embedded.is_some() || self.kind == EditorKind::Console => false,
                None => self.kind == EditorKind::Sample || EditorSettings::get(cx).right_margin,
            },
            has_separators: EditorSettings::get(cx).method_separators
                && matches!(self.kind, EditorKind::MainEditor | EditorKind::Diff | EditorKind::Preview | EditorKind::Definition),
            soft_margins: self.sample.as_ref().map(|sample| sample.soft_margins.clone()).unwrap_or_default(),
            erased: self.erased(cx),
            highlights: self.highlights.clone(),
            bar_width: f32::from(self.bar_width(cx)),
            names: self.names(),
            diagnostics: self.painted_diagnostics(folded_matches, &place, cx),
            tag_lines: self.tag_lines(&pos, cx),
            brace_lines: self
                .highlighted_braces(cx)
                .pair
                .map(|(left, right)| (pos(self.position_of(left)).line, pos(self.position_of(right)).line))
                .filter(|(left, right)| left < right),
            highlighters: self.painted_highlighters(&near, cx),
        }
    }

    /// The range highlighters of the lines `near`.
    fn painted_highlighters(&self, near: &std::ops::Range<usize>, cx: &App) -> Vec<PaintedHighlighter> {
        let projection = self.projection(cx);
        let near_offsets = crate::markup::lines_area(&self.document, near.start, near.end);
        let exact = |start: usize, end: usize| {
            let len = self.document.len_chars();
            let (a, b) = (self.position_of(start.min(len)), self.position_of(end.min(len)));
            match &projection {
                Some(view) => (view.visual(a), if a < b { view.visual_end(b) } else { view.visual(b) }),
                None => (a, b),
            }
        };
        self.highlighters
            .iter()
            .chain(self.annotation_marks())
            .chain(&self.bookmark_highlighters(cx))
            .filter(|highlighter| highlighter.is_near(near, &near_offsets))
            .map(|highlighter| PaintedHighlighter {
                exact: match highlighter.target {
                    crate::markup::TargetArea::Exact { start, end } => Some(exact(start, end)),
                    crate::markup::TargetArea::Lines { .. } => None,
                },
                highlighter: highlighter.clone(),
            })
            .collect()
    }

    /// Replaces the range highlighters (`MarkupModel.removeAllHighlighters`, then
    /// `addRangeHighlighter` for each).
    pub fn set_highlighters(&mut self, mut highlighters: Vec<crate::markup::RangeHighlighter>, cx: &mut Context<Self>) {
        highlighters.sort_by_key(|highlighter| highlighter.layer);
        self.highlighters = Rc::new(highlighters);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    fn search_stripe_color(&self, cx: &App) -> Option<Hsla> {
        self.scheme(cx).attributes_or_fallback("TEXT_SEARCH_RESULT_ATTRIBUTES").and_then(|attributes| attributes.error_stripe).map(hsla)
    }

    /// The error stripe's marks: each highlighter with a stripe color, from the top of the row that its start is in to the one
    /// that its end is in (`offsetsToYPositions`).
    fn update_stripe_marks(&mut self, cx: &mut Context<Self>) {
        let shown = self.kind.error_stripe_visible();
        // `DiffUtil.getLinesRange`: lines deleted at the end of the text have their place in its last one.
        let lines_range = |first: usize, end: usize| {
            let line_start =
                |line| if line < self.document.line_count() { self.document.char_index(line, 0) } else { self.document.len_chars() };
            let start = line_start(first);
            let last = end.min(self.document.line_count());
            start..if last > first { line_start(last - 1) + self.document.line_len(last - 1) } else { start }
        };
        let projection = self.projection(cx);
        let line_height = f32::from(self.metrics(cx).line_height_px());
        let row_y = |offset: usize| {
            let position = self.position_of(offset);
            projection.as_ref().map_or(position, |projection| projection.visual(position)).line as f32 * line_height
        };
        let highlighted = |range: std::ops::Range<usize>, color, thin, layer, problem| {
            let (top, bottom) = (row_y(range.start), row_y(range.end));
            stripe_hover::StripeHighlighter { range, mark: error_stripe::StripeMark { top, bottom, color, thin, layer }, problem }
        };
        let mut marks: Vec<_> = self
            .highlighters
            .iter()
            .filter(|_| shown)
            .filter_map(|highlighter| {
                let color = highlighter.stripe_color?;
                let range = match highlighter.target {
                    crate::markup::TargetArea::Lines { start_line, end_line } => lines_range(start_line, end_line),
                    crate::markup::TargetArea::Exact { start, end } => start..end.min(self.document.len_chars()),
                };
                Some(highlighted(range, color, false, highlighter.layer, None))
            })
            .collect();
        if shown {
            marks.extend(self.diagnostic_marks(cx).into_iter().map(|(range, color, layer, problem)| {
                highlighted(range, color, false, layer, Some((stripe_hover::Rank::Problem(problem.0), problem.1)))
            }));
            marks.extend(
                self.sample_stripe_marks(cx)
                    .into_iter()
                    .map(|(range, color, layer, name)| highlighted(range, color, false, layer, Some((stripe_hover::Rank::Usage, name)))),
            );
            marks.extend(self.occurrence_marks(cx).into_iter().map(|(range, color, layer, tooltip)| {
                highlighted(range, color, false, layer, tooltip.map(|text| (stripe_hover::Rank::Usage, text)))
            }));
            if let Some((from, color)) = self.expanded_from.as_ref().map(|from| from.range).zip(self.search_stripe_color(cx)) {
                let range = self.char_index(from.0)..self.char_index(from.1);
                marks.push(highlighted(range, color, false, expand_word::LAYER, None));
            }
            // `LineStatusMarkerRenderer.createErrorStripeHighlighter`: the changes since the last commit.
            let on_scroll_bar = cx.try_global::<EditorSettings>().is_none_or(|settings| settings.change_marks.on_scroll_bar);
            for change in self.line_status(cx).into_iter().filter(|_| on_scroll_bar) {
                let attributes = self.scheme(cx).attributes_or_fallback(change.stripe_key());
                let Some(color) = attributes.and_then(|attributes| attributes.error_stripe).map(hsla) else { continue };
                marks.push(highlighted(lines_range(change.line1, change.line2), color, true, STATUS_LAYER, None));
            }
        }
        // `GutterLineBookmarkRenderer.createHighlighter`.
        let color = self.scheme(cx).attributes_or_fallback("BOOKMARKS_ATTRIBUTES").and_then(|attributes| attributes.error_stripe);
        if let Some(color) = color.filter(|_| shown).map(hsla) {
            for bookmark in self.bookmarks.iter().filter(|bookmark| bookmark.line < self.document.line_count()) {
                let tooltip = Some((stripe_hover::Rank::Usage, bookmark.tooltip.clone()));
                let range = lines_range(bookmark.line, bookmark.line + 1);
                marks.push(highlighted(range, color, false, gutter_icons::BOOKMARK_LAYER, tooltip));
            }
        }
        // The find bar's matches (`EditorLivePreviewPresentation.defaultAttributes`; the excluded ones have no
        // stripe color), one mark for those of the same lines.
        if let Some(state) = self.highlighted_search().filter(|_| shown)
            && let Some(color) = self.search_stripe_color(cx)
        {
            let mut lines: Vec<_> = state
                .matches
                .iter()
                .filter(|range| !self.excluded.contains(range))
                .map(|&(start, end)| (start..end, self.document.position_of(start).0, self.document.position_of(end).0))
                .collect();
            lines.dedup_by_key(|(_, first, last)| (*first, *last));
            marks.extend(lines.into_iter().map(|(range, ..)| highlighted(range, color, false, OCCURRENCE_LAYER, None)));
        }
        marks.sort_by_key(|highlighter| highlighter.range.start);
        let mirrored = self.mirrored;
        let painted = marks.iter().map(|highlighter| highlighter.mark).collect();
        self.stripe_hover.highlighters = marks;
        self.stripe.update(cx, |stripe, cx| stripe.set_marks(painted, mirrored, cx));
    }

    /// The search matches on the visible lines.
    fn visible_search(&self, cx: &App) -> VisibleSearch {
        if self.search.is_none() {
            return Default::default();
        }
        let line_height = self.metrics(cx).line_height_px();
        let bounds = self.painted.get();
        let projection = self.projection(cx);
        let lines = projection.as_ref().map_or(&self.document, |p| &p.doc).line_count();
        let first = ((self.scroll.y / line_height).floor().max(1.) as usize - 1).min(lines - 1);
        let last = (((self.scroll.y + bounds.size.height) / line_height).ceil() as usize + 1).min(lines - 1);
        let logical = |line, column| projection.as_ref().map_or(Position { line, column }, |p| p.logical(Position { line, column }));
        let from = self.char_index(logical(first, 0));
        let to = self.char_index(logical(last, usize::MAX));
        let (visible, excluded, current) = self.visible_matches(from, to);
        let (selection_start, selection_end) = self.selected_chars();
        let mut fills: Vec<(usize, usize)> = Vec::new();
        for &(start, end) in &visible {
            let pieces = if selection_start == selection_end {
                [(start, end), (end, end)]
            } else {
                [(start, end.min(selection_start)), (start.max(selection_end), end)]
            };
            for (a, b) in pieces {
                if a < b {
                    match fills.last_mut() {
                        Some(last) if last.1 == a => last.1 = b,
                        _ => fills.push((a, b)),
                    }
                }
            }
        }
        let to_positions = |ranges: &[(usize, usize)]| -> Vec<(Position, Position)> {
            ranges.iter().map(|&(a, b)| (self.position_of(a), self.position_of(b))).collect()
        };
        // `LivePreview.isInSelection`: one that only touches the selection isn't in it, nor is the current one.
        let selections: Vec<_> = self.ranges().into_iter().map(|(a, b)| (self.char_index(a), self.char_index(b))).collect();
        let in_selection = |range: &&CharRange| {
            Some(**range) != current
                && selections
                    .iter()
                    .any(|&(from, to)| from.max(range.0) <= to.min(range.1) && to != range.0 && range.1 != from && from != to)
        };
        let selected: Vec<_> = visible.iter().chain(&excluded).filter(in_selection).copied().collect();
        VisibleSearch {
            matches: to_positions(&visible),
            fills: to_positions(&fills),
            selected: to_positions(&selected),
            excluded: to_positions(&excluded),
            current: current.map(|(a, b)| (self.position_of(a), self.position_of(b))),
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_selection(cx);
        self.share_selection(cx);
        self.completion_watch(window, cx);
        self.watch_parameters(window, cx);
        self.watch_occurrences(cx);
        self.watch_fragments(window, cx);
        self.watch_names(cx);
        self.watch_inlay_hints(cx);
        self.watch_colors(cx);
        self.watch_links(cx);
        self.watch_code_lenses(cx);
        self.watch_folding(cx);
        self.follow_rows(cx);
        self.keep_top_row(cx);
        self.update_search_marks(cx);
        if self.once_shown.is_some() || self.from_top_pending.is_some() {
            if self.painted.get().size.height > px(0.) {
                let scroll = self.once_shown.take();
                self.scroll_at_once();
                match scroll {
                    None => self.scroll_as_before(cx),
                    Some(FirstScroll::Center) => self.scroll_caret_to_center(cx),
                    Some(FirstScroll::Top) => self.scroll_caret_to_top(cx),
                    Some(FirstScroll::Relative) => self.scroll_to_caret(cx),
                    Some(FirstScroll::End) => self.show_console_end(cx),
                }
                self.from_top_pending = None;
            } else {
                let editor = cx.entity().downgrade();
                window.on_next_frame(move |_, cx| {
                    editor.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        }
        if self.past_end.take() {
            self.scroll_at_once();
            self.clamp_scroll(cx);
        }
        if self.caret_covered.take() {
            self.scroll_at_once();
            self.scroll_to_center(self.caret, cx);
        }
        self.note_far_carets(window, cx);
        self.reveal_caret_column(window, cx);
        self.glide(window, cx);
        self.note_top_row(cx);
        self.update_inspection_popup(window, cx);
        self.watch_selection(false, window, cx);
        self.follow_scroll_with_toolbar(window, cx);
        self.ensure_parsed(cx);
        // The view may get higher until the frame is painted.
        let height = self.painted_bounds().size.height.max(window.viewport_size().height);
        let frame = self.frame_of(self.lines_near_view(height, cx), window, cx);
        let gutter = self.gutter(cx);
        let bar_width = self.bar_width(cx);
        let (stripe, horizontal, plain_bar) = (self.stripe.clone(), self.horizontal.clone(), self.plain_bar.clone());
        let legacy = scrollbar::style(cx) == scrollbar::Style::Legacy;
        let horizontal_space = self.horizontal.read(cx).takes_space(cx);
        let status_colors = diagnostics::StatusColors {
            background: self.background(cx),
            hover: frame.colors.status_hover,
            pressed: frame.colors.status_pressed,
            radius: frame.colors.status_button_radius,
        };
        let embedded = self.embedded.clone();
        let dragging = self.drag.is_some() || self.kept.is_some();
        let mirrored = self.mirrored;
        // A diff editor's inspection widget shows no toolbar (its analyzer status has none).
        let small_status = self.kind == EditorKind::Diff;
        let status_shown = self.kind.error_stripe_visible();
        // A sample's `DumbTrafficLightRenderer` has nothing to show, but keeps the room (`RedesignedInspectionsManager`).
        let has_status = status_shown && self.kind != EditorKind::Sample && self.inspected != Inspected::Not;
        // In a modal dialog a widget has its room but stays empty: `trafficLightIconUpdateQueue` sets a new status without a
        // modality, so not before the dialog has closed.
        let is_modal = jolt_ui::dialog::is_modal(window, cx);
        // `setTrafficLightIconVisible`: a field without its widget keeps no room for it, once its first status has told so.
        let status_has_room = status_shown && (embedded.is_none() || is_modal || self.field_has_status());
        let has_status = has_status && status_has_room && !is_modal;
        let status_panel = has_status.then(|| self.status_panel(status_colors, gutter.width, window, cx));
        let hint = self.render_hint(cx);
        let balloons = self.balloons.render(&cx.entity(), window, cx);
        let parameters = self.render_parameters(cx);
        self.update_light_bulb(window, cx);
        let light_bulb = self.render_light_bulb(window, cx);
        let sticky_lines = self.render_sticky_lines(&frame, gutter, window, cx);
        let preview = self.render_preview(window, cx);
        let arrows = self.fold_arrows(&gutter, window, cx);
        let fragment = self.render_fragment(window, cx);
        let icon_tooltip = self.render_icon_tooltip(window, cx);
        let stripe_cursor = if self.stripe_hover.hand { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::Arrow };
        let main = jolt_ui::text_drag::takes_external(div())
            .id("editor")
            .track_focus(&self.focus_handle)
            .when_some(self.own_background(cx), |main, background| main.bg(background))
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(parameters.map(|hint| div().absolute().size_full().child(hint)))
            .children(hint.map(|hint| div().absolute().size_full().child(hint)))
            .children(balloons)
            .children(self.replacement_balloon(cx).map(|balloon| div().absolute().size_full().child(balloon)))
            .on_scroll(cx.listener(Self::on_scroll))
            .when(!self.renderer_mode, |main| main.key_context(self.key_context()).on_action(cx.listener(Self::perform)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event, window, cx| {
                    if this.release_over_numbers(event, cx) {
                        return;
                    }
                    this.release_over_icon(event, cx);
                    this.end_drag();
                    this.release_link(event, window, cx);
                    this.release_unchanged(event.position, window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::release_lens))
            .on_mouse_move(cx.listener(Self::on_hover_move))
            .on_mouse_move(cx.listener(Self::on_link_move))
            .on_mouse_move(cx.listener(Self::on_folding_move))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.move_over_icons(event.position, window, cx);
                this.hover_annotation(Some(event.position), cx);
                if event.pressed_button.is_none() {
                    this.move_over_unchanged(Some(event.position), cx);
                }
                this.move_over_selection(event, window, cx);
                this.move_over_console(Some(event.position), window, cx);
            }))
            .on_modifiers_changed(cx.listener(Self::on_link_keys))
            .on_modifiers_changed(cx.listener(|this, _, window, cx| this.key_released_over_selection(window, cx)))
            .on_key_up(cx.listener(|this, _, window, cx| this.key_released_over_selection(window, cx)))
            .on_hover(cx.listener(|this, inside: &bool, window, cx| {
                this.on_hover_change(inside, window, cx);
                if !inside {
                    this.on_gutter_hover(false, cx);
                    this.close_folded_text(cx);
                    this.hover_annotation(None, cx);
                    this.update_hovered_lens(None, cx);
                    this.move_over_unchanged(None, cx);
                    this.move_over_console(None, window, cx);
                }
            }))
            .child(self.watch_icon_tooltip(cx))
            .child(self.hover_watch(cx))
            .children(self.selection_toolbar_watch(cx))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    if this.release_over_numbers(event, cx) {
                        return;
                    }
                    // The listeners of a drag come with the next frame, which a quick click doesn't wait for.
                    this.release_kept(cx);
                    this.release_over_icon(event, cx);
                    this.release_unchanged(event.position, window, cx);
                    this.click_annotation(event, window, cx);
                    this.release_placeholder(event.position, window, cx);
                    this.release_lens(event, window, cx);
                    if this.end_drag() {
                        cx.notify();
                    }
                    this.release_link(event, window, cx);
                    this.release_console(event.position, window, cx);
                    this.release_selection(event.click_count, window, cx);
                }),
            )
            .on_mouse_move(move |_, _, cx| {
                stripe.update(cx, |stripe, cx| stripe.pane_mouse_moved(cx));
                horizontal.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
                if let Some(bar) = &plain_bar {
                    bar.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
                }
            })
            // In the legacy style the horizontal bar is opaque and takes its height from the view.
            .child(
                div()
                    .relative()
                    .size_full()
                    .pb(if horizontal_space { scrollbar::THICKNESS } else { px(0.) })
                    .child(frame.canvas(gutter, dragging))
                    .children(self.gutter_icons(&gutter, cx))
                    .children(self.area_bars(&gutter, cx))
                    .children(self.annotation_cursor(&gutter))
                    .children(arrows)
                    // `updateFreePainters`: the pointer's height while it is over the extra right
                    // free painters area, where the VCS markers are.
                    .when(self.marked_changes(cx).is_some() && embedded.is_none() && !mirrored, |d| {
                        d.child(
                            div()
                                .id("marker-hover")
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(gutter.extra_right_free_painters_x()))
                                .w(px(gutter.extra_right_free_painters_width()))
                                // `EditorGutterComponentImpl.getGutterCursor`: a click does something here.
                                .when(self.marker_hover_y.is_some_and(|y| !self.line_status_at(y, cx).is_empty()), |d| d.cursor_pointer())
                                // `mouseMoved` isn't called while a button is held, as when a tab is dragged over here.
                                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                    if event.pressed_button.is_none() && this.marker_hover_y != Some(event.position.y) {
                                        this.marker_hover_y = Some(event.position.y);
                                        cx.notify();
                                    }
                                }))
                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    if !*hovered && this.marker_hover_y.take().is_some() {
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .children(sticky_lines)
            .children(light_bulb)
            // An embedded editor has none of the file editor's decorations.
            .children(self.plain_bar.as_ref().filter(|_| self.excerpt.is_some()).map(|bar| scrollbar::overlay(bar, Axis::Vertical, false)))
            .when((embedded.is_none() || self.field_bars) && self.excerpt.is_none(), |main| {
                main
                    // The scroll pane's bars (`JBScrollPane.Layout`): the error stripe over the right of the
                    // text below the status panel; the horizontal bar from the gutter to the stripe over
                    // the text, or to the edge below it when opaque.
                    .child(
                        div()
                            .id("error-stripe")
                            .cursor(stripe_cursor)
                            .when(status_shown, |d| {
                                d.on_mouse_move(cx.listener(Self::on_stripe_move))
                                    .on_hover(cx.listener(Self::on_stripe_hover))
                                    .on_scroll(cx.listener(Self::on_stripe_scroll))
                                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_stripe_right_click))
                            })
                            .absolute()
                            .when(mirrored, |d| d.left_0())
                            .when(!mirrored, |d| d.right_0())
                            .top(if !status_has_room {
                                px(0.)
                            } else if small_status || !has_status {
                                STATUS_ICON_SIZE
                            } else {
                                STATUS_PANEL_SIZE
                            })
                            .bottom(if horizontal_space { scrollbar::THICKNESS } else { px(0.) })
                            .w(bar_width)
                            .map(|area| match &self.plain_bar {
                                Some(bar) => area.child(bar.clone()),
                                None => area.child(self.stripe.clone()),
                            }),
                    )
                    .children(status_panel)
                    .child(
                        div()
                            .absolute()
                            .left(if mirrored { if legacy { px(0.) } else { bar_width } } else { px(gutter.width) })
                            .right(if mirrored {
                                px(gutter.width)
                            } else if legacy {
                                px(0.)
                            } else {
                                bar_width
                            })
                            .bottom_0()
                            .h(scrollbar::THICKNESS)
                            .child(self.horizontal.clone()),
                    )
            });
        // The find bar is the editor's header (`EditorImpl.setHeaderComponent`): above the
        // gutter and text, across the editor's width.
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(self.search_bar.clone())
            .child(main)
            .children(preview)
            .children(fragment)
            .children(icon_tooltip)
            .children(self.stripe_hover.menu.render(window))
            .children(self.render_lens_menu(window))
    }
}

/// What `HintManager.HIDE_BY_ANY_KEY` listens to: each key that can be an action. gpui takes a modifier that is pressed and let go on
/// its own for a keystroke too.
fn on_any_key(cx: &mut App, mut pressed: impl FnMut(&mut Window, &mut App) + 'static) -> gpui::Subscription {
    cx.intercept_keystrokes(move |event, window, cx| {
        if !matches!(&*event.keystroke.key, "shift" | "control" | "alt" | "platform" | "function") {
            pressed(window, cx);
        }
    })
}

/// `DiffDrawUtil.lineToY`: the row at whose top a line of `source` starts, or ends. Past the last line, it is the last line's
/// with a row for each line past it.
fn line_row(source: &Document, projection: Option<&projection::Projection>, line: usize, start: bool) -> usize {
    let count = source.line_count();
    let row = |line: usize, column: usize| projection.map_or(line, |p| p.visual(Position { line, column }).line);
    if line >= count {
        row(count - 1, usize::MAX) + line - count + usize::from(!start)
    } else if start {
        row(line, 0)
    } else {
        row(line, usize::MAX) + 1
    }
}

/// `EditorUtil.logicalLineToYRange`: the rows that a line of `source` shows in, and those it alone does.
fn line_rows(source: &Document, projection: Option<&projection::Projection>, line: usize) -> crate::line_status::LineRows {
    let count = source.line_count();
    if line >= count {
        let row = line_row(source, projection, count - 1, false) + line - count;
        return crate::line_status::LineRows { all: row..row + 1, own: Some(row..row + 1) };
    }
    let all = line_row(source, projection, line, true)..line_row(source, projection, line, false);
    // Whether the line break before `line` is folded.
    let joined = |line: usize| line > 0 && line < count && projection.is_some_and(|p| p.is_folded(source.char_index(line, 0) - 1));
    let own = all.start + usize::from(joined(line))..all.end - usize::from(joined(line + 1));
    crate::line_status::LineRows { own: (own.start < own.end).then_some(own), all }
}

/// The blocks of changes shown in the rows `shown`, first and last.
fn marker_blocks(
    ranges: &[crate::line_status::MarkedRange],
    source: &Document,
    projection: Option<&projection::Projection>,
    shown: (usize, usize),
) -> Vec<crate::line_status::ChangesBlock> {
    // `EditorUtil.yToLogicalLineRange`.
    let line = |row: usize, column: usize| match projection {
        Some(p) => p.logical(Position { line: row.min(p.doc.line_count() - 1), column }).line,
        None => row,
    };
    crate::line_status::visible_blocks(ranges, (line(shown.0, 0), line(shown.1, usize::MAX)), |line| line_rows(source, projection, line))
}

/// The ranges after `change`, without those it leaves nothing of.
fn moved_ranges(ranges: &[(usize, usize)], change: &crate::DocumentChange) -> Vec<(usize, usize)> {
    ranges.iter().filter_map(|&(start, end)| crate::apply_change(start..end, change)).map(|range| (range.start, range.end)).collect()
}

/// The ranges after `replacements`, sorted and apart, are each made in turn.
fn ranges_after_replacing(ranges: &[(usize, usize)], replacements: &[(usize, usize, String)]) -> Vec<(usize, usize)> {
    let at = Position { line: 0, column: 0 };
    replacements.iter().rev().fold(ranges.to_vec(), |ranges, (start, end, text)| {
        let (range, inserted, parts) = (*start..*end, text.chars().count(), Default::default());
        let text = text.as_str().into();
        moved_ranges(&ranges, &crate::DocumentChange { start: at, end: at, inserted_lines: 0, range, inserted, text, parts })
    })
}

#[test]
fn excluded_matches_follow_a_replace_all_around_them() {
    let replacements = [(0, 3, "a".to_owned()), (8, 11, "longer".to_owned())];
    assert_eq!(ranges_after_replacing(&[(4, 7), (12, 15)], &replacements), [(2, 5), (13, 16)]);
}

/// The text viewport and visible selection serve both painting and mouse hit testing.
struct TextLayout {
    first: usize,
    last: usize,
    text: gpui::Hitbox,
    selection: Vec<Row>,
    selected_text: Vec<gpui::Hitbox>,
    placeholders: Vec<Row>,
    over_placeholders: Vec<gpui::Hitbox>,
}

/// A row as the gutter shows its line beside it.
struct LineBeside {
    line: usize,
    /// Whether the line's number and annotation are here.
    starts: bool,
    /// Where they are.
    top: Pixels,
    /// What the row takes of an annotation's background.
    background: (Pixels, Pixels),
}

impl Frame {
    /// The lines of some rows as the gutter shows them. The number and the annotation of a wrapped line that starts above the
    /// view stay at the view's top while it goes on (`EditorGutterComponentImpl.doPaintLineNumbers`, `paintAnnotations`).
    fn lines_beside(&self, rows: std::ops::Range<usize>, bounds: Bounds<Pixels>) -> Vec<LineBeside> {
        let view_top = bounds.origin.y;
        let line_beside = |row: usize| {
            let (line, starts_wrapped, ends_wrapped) = match &self.projection {
                Some(projection) => projection.line_shown(row)?,
                None => (row, false, false),
            };
            let row_top = view_top + self.line_height * row as f32 - self.scroll.y;
            let top = if row_top < view_top && ends_wrapped { view_top } else { row_top };
            let end = top + self.line_height;
            // Not over the background of the line that stays above.
            let is_under_kept = starts_wrapped && view_top < row_top && row_top < view_top + self.line_height;
            let from = if is_under_kept { view_top + self.line_height } else { top };
            Some(LineBeside { line, starts: !starts_wrapped || row_top <= view_top, top, background: (from, end) })
        };
        rows.filter_map(line_beside).collect()
    }

    fn canvas(self, gutter: GutterLayout, dragging: bool) -> impl IntoElement {
        canvas(
            move |bounds, window, _| {
                let layout = self.layout(bounds, gutter, dragging, window);
                (self, layout)
            },
            move |bounds, (frame, layout), window, cx| frame.paint(bounds, gutter, layout, dragging, window, cx),
        )
        .size_full()
    }
    fn layout(&self, bounds: Bounds<Pixels>, gutter: GutterLayout, dragging: bool, window: &mut Window) -> TextLayout {
        let line_height = self.line_height;
        let first = (self.scroll.y / line_height).floor().max(0.) as usize;
        let last = (((self.scroll.y + bounds.size.height) / line_height).ceil() as usize).min(self.document.line_count());
        let text_area = if self.mirrored {
            Bounds::from_corners(
                point(bounds.origin.x + self.mirrored_inset, bounds.origin.y),
                point(bounds.right() - px(gutter.width), bounds.bottom()),
            )
        } else {
            Bounds::from_corners(point(bounds.origin.x + px(gutter.width), bounds.origin.y), bounds.bottom_right())
        };
        let text = window.insert_hitbox(text_area, gpui::HitboxBehavior::Normal);
        let mut layout = TextLayout {
            first,
            last,
            text,
            selection: Vec::new(),
            selected_text: Vec::new(),
            placeholders: Vec::new(),
            over_placeholders: Vec::new(),
        };
        for (start, end) in self.selected_spans(first..last) {
            layout.selection.extend(self.rows(start, end, first, last, bounds, text_area, true, window));
        }
        if self.selection.is_some() {
            // EditorImpl.getDefaultCursor: the I-beam becomes an arrow over selected text,
            // except during a drag. Clip the hits like the selection, clear of the gutter.
            if !dragging {
                for rect in self.selected_places(first..last, bounds, text_area, window) {
                    let hit = rect.intersect(&text_area);
                    if hit.size.width > px(0.) && hit.size.height > px(0.) {
                        layout.selected_text.push(window.insert_hitbox(hit, gpui::HitboxBehavior::Normal));
                    }
                }
            }
        }
        self.select_rows_between(&mut layout.selection, first..last, bounds, text_area, window);
        for shown in self.placeholders(first..last) {
            let place = |at| {
                let (line, column) = self.document.position_of(at);
                Position { line, column }
            };
            layout.placeholders.extend(self.rows(place(shown.start), place(shown.end), first, last, bounds, text_area, true, window));
        }
        for row in layout.placeholders.iter().filter(|_| !self.thumbnail) {
            let rect = Bounds::from_corners(point(px(row.left), px(row.top)), point(px(row.right), px(row.bottom)));
            layout.over_placeholders.push(window.insert_hitbox(rect.intersect(&text_area), gpui::HitboxBehavior::Normal));
        }
        // `setCustomCursor`, and `canDoAction` in the gutter.
        for wave in self.waves.iter().filter(|wave| (first..last).contains(&wave.row)) {
            let top = bounds.origin.y + line_height * wave.row as f32 - self.scroll.y;
            let row = Bounds::new(point(bounds.origin.x, top), size(bounds.size.width, line_height)).intersect(&bounds);
            layout.over_placeholders.push(window.insert_hitbox(row, gpui::HitboxBehavior::Normal));
        }
        layout
    }

    fn paint(self, bounds: Bounds<Pixels>, gutter: GutterLayout, layout: TextLayout, dragging: bool, window: &mut Window, cx: &mut App) {
        // Typed text and input methods reach the editor through its input handler.
        if !self.thumbnail {
            jolt_ui::ide_scale::handle_input(window, &self.focus_handle, ElementInputHandler::new(bounds, self.entity.clone()), cx);
        }
        // A selection is dragged on outside the editor too.
        if dragging {
            let editor = self.entity.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    editor.update(cx, |editor, cx| {
                        if !editor.drag_kept(event, window, cx) {
                            editor.on_mouse_drag(event, window, cx);
                        }
                    });
                }
            });
            let editor = self.entity.clone();
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    editor.update(cx, |editor, cx| {
                        if event.button == MouseButton::Left && editor.release_kept(cx) {
                            return;
                        }
                        if editor.press.as_ref().is_none_or(|press| press.button() == event.button) {
                            editor.end_drag();
                            editor.release_selection(event.click_count, window, cx);
                            cx.notify();
                        }
                    });
                }
            });
        }
        let TextLayout { first, last, text, selection, selected_text, placeholders, over_placeholders } = layout;
        if !self.thumbnail {
            let style = if self.has_link { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::IBeam };
            window.set_cursor_style(style, &text);
        }
        for hit in selected_text.iter().filter(|_| !self.has_link) {
            window.set_cursor_style(gpui::CursorStyle::Arrow, hit);
        }
        for hit in &over_placeholders {
            window.set_cursor_style(gpui::CursorStyle::PointingHand, hit);
        }
        if !self.thumbnail && self.embedded.is_none() {
            if let Some(style) = jolt_ui::text_drag::cursor(window, cx) {
                window.set_window_cursor_style(style);
            }
            let (editor, hit) = (self.entity.clone(), text.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble && hit.is_hovered(window) {
                    editor.update(cx, |editor, cx| editor.text_dragged_over(event, window, cx));
                }
            });
            let (editor, hit) = (self.entity.clone(), text.clone());
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture && hit.is_hovered(window) {
                    editor.update(cx, |editor, cx| editor.drop_text(event, window, cx));
                }
            });
        }
        let text_area = text.bounds;
        let line_height = self.line_height;
        let embedded = self.embedded.is_some();
        let settings = EditorSettings::get(cx);
        let decorations = self.entity.read(cx).decorations(cx);
        let line_numbers = self.excerpt.map_or(decorations.line_numbers && !embedded, |excerpt| excerpt.first_line.is_some());
        let numbers = self.excerpt.and_then(|excerpt| excerpt.first_line).map(fragment::LineNumbers::From).or(self.line_numbers);
        let line_top = |line: usize| bounds.origin.y + line_height * line as f32 - self.scroll.y;
        let text_x = text_area.origin.x - self.scroll.x;

        if let Some(color) = self.colors.own_gutter {
            let x = self.gutter_x(bounds, 0., gutter.separator_x);
            window.paint_quad(fill(Bounds::new(point(x, bounds.origin.y), size(px(gutter.separator_x), bounds.size.height)), color));
        }
        self.paint_backdrops((first, last), bounds, text_area, window);
        // The caret row, across the gutter and the text (`paintCaretRowBackground` and the caret
        // row attributes of `IterationState`).
        // CaretData.createCaretData has one visual caret row and arrays for all selections.
        if let Some(color) = self.colors.caret_row.filter(|_| !embedded && (first..last).contains(&self.caret.line)) {
            let width = if self.caret_row_in_gutter { px(gutter.width) } else { bounds.size.width };
            window.paint_quad(fill(Bounds::new(point(bounds.origin.x, line_top(self.caret.line)), size(width, line_height)), color));
        }
        let caret_logical = self.projection.as_ref().map_or(self.caret.line, |p| p.logical(self.caret).line);

        // The gutter's separator (`paintWhitespaceSeparator`), under the line markers.
        if let Some(color) = self.colors.separator.filter(|_| !embedded) {
            window.paint_quad(fill(
                Bounds::new(point(self.gutter_x(bounds, gutter.separator_x, 1.), bounds.origin.y), size(px(1.), bounds.size.height)),
                color,
            ));
        }

        self.paint_highlighters(bounds, gutter, text_area, first, last, window);
        for wave in self.waves.iter().filter(|wave| (first..last).contains(&wave.row)) {
            use crate::diff_line_separator::{paint_wave, wave_color};
            let (top, color) = (line_top(wave.row), wave_color(&self.scheme));
            paint_wave(bounds, top, f32::from(line_height), self.mirrored, color, wave.is_hovered, window, cx);
        }
        // `XmlTagTreeHighlightingPass.createHighlighter`, in the free painters' area, which is empty.
        for &(from, to, color) in self.tag_lines.iter().filter(|_| !embedded) {
            let (top, bottom) = (line_top(from).max(bounds.top()), (line_top(to) + line_height).min(bounds.bottom()));
            if top < bottom {
                let x = self.gutter_x(bounds, gutter.folding_area().0 - 1., 2.);
                window.paint_quad(fill(Bounds::new(point(x, top), size(px(2.), bottom - top)), color));
            }
        }
        let syntax_styles = self.syntax_styles(first..last, text_area.size.width);
        self.paint_text_backgrounds(&syntax_styles, bounds, text_area, first, last, window);

        // Find matches, then the selection, over the caret row in the text area (`EditorPainter`
        // with rounded, hugging highlighting; the selection's layer is above the matches').
        let folded = self.folded_attributes().cloned();
        let placeholders = self.paint_placeholder_problems(placeholders, bounds, text_area, (first, last), window);
        if let Some(color) = folded.and_then(|folded| folded.background) {
            self.fill_rows(&placeholders, hsla(color), text_area, window);
        }
        if let Some(color) = self.colors.search_result {
            let fills = self.match_fills.iter();
            let rows: Vec<_> =
                fills.flat_map(|&(start, end)| self.rows(start, end, first, last, bounds, text_area, true, window)).collect();
            self.fill_rows(&rows, color, text_area, window);
        }
        if !selection.is_empty() && self.paint_selection {
            let color = if self.focused { self.colors.selection } else { self.colors.selection_inactive };
            self.fill_rows(&selection, color, text_area, window);
        }

        // The right margin (`paintRightMargin`): `(int)(left inset + margin * space width)`.
        if self.right_margin_shown {
            let soft = self.scheme.color("VISUAL_INDENT_GUIDE").map(hsla);
            let soft = soft.into_iter().flat_map(|color| self.soft_margins.iter().map(move |margin| (*margin, color)));
            for (margin, color) in soft.chain(self.colors.right_margin.map(|color| (self.right_margin, color))) {
                let x = text_x + px((margin as f32 * self.metrics.space_width).floor());
                if x >= self.text_clip(text_area).origin.x {
                    window.paint_quad(fill(Bounds::new(point(x, bounds.origin.y), size(px(1.), bounds.size.height)), color));
                }
            }
        }

        // The VCS markers (`LineStatusMarkerDrawUtil.paintDefault` in the New UI): a rounded bar of
        // the change's color over its rows, or one 2 * 5 - 2 tall around a deletion's place.
        if let Some(ranges) = self.line_status.as_ref().filter(|_| !embedded) {
            let (theme, scheme) = (cx.theme(), &self.scheme);
            let scale = self.metrics.scale;
            let width = (theme.int("Gutter.VcsChanges.width", crate::line_status::MARKER_WIDTH) as f32 * scale).round();
            let x = self.gutter_x(bounds, gutter.extra_right_free_painters_x() + crate::line_status::MARKER_OFFSET, width);
            let half = (crate::line_status::DELETED_MARKER_HALF_HEIGHT * scale).round();
            let blocks = marker_blocks(ranges, &self.source, self.projection.as_deref(), (first, last.saturating_sub(1)));
            let color = |key: &'static str| scheme.color(key).map(hsla);
            let area = crate::line_status::painting::MarkerArea {
                x,
                width,
                half,
                top: line_top(0),
                line_height,
                hover_y: self.marker_hover_y,
                color: &color,
            };
            area.paint(&blocks, window, cx);
        }

        // Text annotations (`paintAnnotations`): column after column from the gutter's left edge,
        // each line's background across the column and its text at the column's start, in the UI
        // font on the text baseline, clipped to their area.
        if let Some(annotation) = self.annotation.as_ref().filter(|_| !embedded) {
            let theme = cx.theme();
            let ui_font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            let ui_size = theme.ui_font_size;
            let ui_metrics = FontMetrics::new(&theme.ui_font_family, ui_size, gpui::FontWeight::NORMAL, cx);
            let left = self.gutter_x(bounds, 0., gutter.annotations_width);
            let area = Bounds::new(point(left, bounds.origin.y), size(px(gutter.annotations_width), bounds.size.height));
            window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
                let mut x = left;
                for (column, width) in annotation.columns() {
                    for LineBeside { line, starts, top, background: (from, to) } in self.lines_beside(first..last, bounds) {
                        // `DiffLineSeparatorRenderer.paint` fills it.
                        if self.unnumbered.contains(&line) {
                            continue;
                        }
                        let Some((line, foreground, background)) = annotation.line(line) else { continue };
                        if let Some(background) = background {
                            window.paint_quad(fill(Bounds::new(point(x, from), size(px(width), to - from)), background));
                        }
                        let Some(text) = column.lines.get(line).filter(|text| starts && !text.is_empty()) else { continue };
                        let run = TextRun {
                            len: text.len(),
                            font: ui_font.clone(),
                            color: foreground,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(text.clone(), ui_size, &[run], None);
                        let baseline = f32::from(top) as i32 + self.metrics.ascent;
                        let origin = point(x + px(column.left_margin), ui_metrics.top_for_baseline(baseline));
                        shaped.paint(origin, ui_metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                    }
                    x += px(width);
                }
            });
        }

        // Line numbers, right-aligned in their area, on the text baseline (`doPaintLineNumbers`).
        let number_right = self.gutter_x(bounds, gutter.line_numbers_x, gutter.line_numbers_width) + px(gutter.line_numbers_width);
        // Mirrored (`paintLineNumbers` with the mirror transform): left-aligned a pixel before
        // the mirrored area's start.
        let number_left = self.gutter_x(bounds, gutter.line_numbers_x, gutter.line_numbers_width) - px(1.);
        let numbered = if line_numbers { self.lines_beside(first..last, bounds) } else { Vec::new() };
        for LineBeside { line: number, top, .. } in numbered.into_iter().filter(|line| line.starts && !self.unnumbered.contains(&line.line))
        {
            let text: SharedString = match settings.numeration {
                _ if let Some(numbers) = numbers => match numbers.number(number) {
                    Some(number) => number,
                    None => continue,
                },
                1 => number.abs_diff(caret_logical),
                2 if number != caret_logical => number.abs_diff(caret_logical),
                _ => number + 1,
            }
            .to_string()
            .into();
            let color = match self.colors.line_number_on_caret_row {
                Some(color) if number == caret_logical => color,
                _ => self.line_number_color(number),
            };
            let shaped = self.shape(text, self.number_font_size, color, window);
            let width = px(string_width(f32::from(shaped.width)));
            let baseline = f32::from(top) as i32 + self.metrics.ascent;
            let x = if self.mirrored { number_left } else { number_right - width };
            let origin = point(x, px(0.) + self.number_metrics.top_for_baseline(baseline));
            shaped.paint(origin, self.number_metrics.line_height(), TextAlign::Left, None, window, cx).ok();
        }

        // The text, clipped to the area right of the gutter.
        let mut widths = Vec::new();
        let text_metrics = self.metrics.font;
        let carets = window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
            let mut carets = Vec::new();
            if !embedded && decorations.indent_guides {
                self.paint_indent_guides((first, last), bounds, text_area, window, cx);
            }
            if self.has_separators && !embedded {
                self.paint_separators((first, last), bounds, text_area, window);
            }
            let styles = self.with_diagnostic_colors(syntax_styles.clone(), first..last, false);
            let styles = self.with_diagnostic_colors(self.with_placeholders(styles, first..last), first..last, true);
            let mut styles = styles;
            if let Some(color) = self.colors.search_result_text {
                let matches = self
                    .matches
                    .iter()
                    .map(|&(a, b)| self.document.char_index(a.line, a.column)..self.document.char_index(b.line, b.column));
                styles = highlighting::recolored(styles, matches, color);
            }
            // `HighlighterLayer.SELECTION`, over all of these.
            let selections = if self.paint_selection { self.selected_spans(first..last) } else { Vec::new() };
            if let Some(color) = self.colors.selected_text {
                let selected =
                    selections.iter().map(|&(a, b)| self.document.char_index(a.line, a.column)..self.document.char_index(b.line, b.column));
                styles = highlighting::recolored(styles, selected, color);
            }
            let (styles, wrap_signs, sign_color) = self.wrap_signs(styles, first..last, cx);
            let mut whitespaces = self.whitespaces(!embedded && decorations.whitespaces, settings.space_regions);
            for line in first..last {
                let display = self.display_line(line, text_area.size.width);
                let shaped = self.shape_line(line, &display, &styles, window);
                let x = text_x + display.x;
                // Only a part of a long line is laid out.
                if !display.long {
                    let lenses = self.lens_row(line).map_or(0., code_lens::LensRow::right);
                    widths.push((line, f32::from(shaped.width).max(lenses)));
                }
                let x_for_column = |column: usize, past_hints: bool| {
                    text_x
                        + match past_hints {
                            true => display.x_past_hints(column, &shaped, &self.metrics),
                            false => display.x_for_column(column, &shaped, &self.metrics),
                        }
                };
                if let Some((lenses, row)) = self.lenses.as_ref().zip(self.lens_row(line)) {
                    let (left, top) = (f32::from(text_x), f32::from(line_top(line)));
                    let is_selected = self.paint_selection && self.is_row_selected(line);
                    lenses.paint(row, left, top, self.metrics.ascent, is_selected, window, cx);
                    continue;
                }
                self.paint_effects(&self.diagnostics, &styles, line, line_top(line), text_x, x_for_column, window, cx);
                let baseline = f32::from(line_top(line)) as i32 + self.metrics.ascent;
                shaped.paint(x, baseline, &text_metrics, window, cx);
                if let Some(marks) = &mut whitespaces {
                    let last = display.first_column + display.starts.len().saturating_sub(1);
                    let text = self.document.line_slice(line, display.first_column, last);
                    let sides = |column: usize| {
                        let start = x + display.x_past_hints(column, &shaped, &self.metrics);
                        (start, x + display.x_for_column(column + 1, &shaped, &self.metrics))
                    };
                    let row = (line, display.first_column, &text[..]);
                    self.paint_whitespaces(marks, row, sides, line_top(line), &selections, self.text_clip(text_area), window, cx);
                }
                if let Some(style) = &self.hint_style {
                    for (gap, left) in display.placed_gaps(&shaped, &self.metrics) {
                        let (left, top) = (f32::from(text_x + left), f32::from(line_top(line)));
                        style.paint(gap.hint, &self.hints.hints[gap.hint], left, top, self.metrics.line_height, window, cx);
                    }
                }
                for sign in wrap_signs.iter().filter(|sign| sign.line == line) {
                    let Some(symbol) = self.document.char_at(line, sign.column) else { continue };
                    let symbol = self.shape(symbol.to_string().into(), self.font_size, sign_color, window);
                    // `TextBasedSoftWrapPainter`: above the font's own descent, without the half of the line spacing under the text.
                    let baseline = f32::from(line_top(line)) as i32 + self.metrics.line_height - self.metrics.font.descent;
                    let left = (x + display.x_for_column(sign.column, &shaped, &self.metrics)).floor();
                    let origin = point(left, text_metrics.top_for_baseline(baseline));
                    symbol.paint(origin, text_metrics.line_height(), TextAlign::Left, None, window, cx).ok();
                }
                if self.caret_visible {
                    for (p, in_tab) in self.secondary.iter().filter(|(place, _)| place.line == line) {
                        let in_tab = px(*in_tab as f32 * self.metrics.space_width);
                        let left = x + display.x_for_column(p.column, &shaped, &self.metrics) + in_tab;
                        carets.push(self.drawn_caret(*p, left, (&display, &shaped, &styles)));
                    }
                }
                if self.caret_visible && (line == self.caret.line || self.block.is_some_and(|b| (b.first..=b.last).contains(&line))) {
                    let col = self.block.map_or(self.caret.column, |b| crate::column::position(&self.document, line, b.lead).column);
                    let gaps = display.gaps.iter().filter(|gap| gap.column == col).take(self.caret_past_hints);
                    let hints = px(gaps.map(|gap| gap.width).sum());
                    let in_tab = px(self.caret_in_tab as f32 * self.metrics.space_width);
                    let left = x + display.x_for_column(col, &shaped, &self.metrics) + hints + in_tab;
                    carets.push(self.drawn_caret(Position { line, column: col }, left, (&display, &shaped, &styles)));
                }
            }
            if let Some(marks) = whitespaces {
                marks.paint_dots(self.text_clip(text_area), window, cx);
            }
            // An embedded editor's placeholder while it is empty (`EditorImpl.setPlaceholder`),
            // in the grayed text color.
            if let Some(placeholder) = self.embedded.clone().filter(|_| self.document.len_chars() == 0) {
                // `layoutCompoundLabel` clips it to the editor's inner width.
                let available = f32::from(text_area.origin.x + text_area.size.width - text_x);
                let placeholder = jolt_ui::text_metrics::clip_string(&placeholder, available, &self.font, self.font_size, window).into();
                let shaped = self.shape(placeholder, self.font_size, self.colors.placeholder, window);
                let baseline = f32::from(line_top(0)) as i32 + self.metrics.ascent;
                let origin = point(text_x, text_metrics.top_for_baseline(baseline));
                shaped.paint(origin, text_metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            }
            carets
        });

        // The excluded matches struck through (`EditorLivePreviewPresentation.excludedAttributes`, `EditorPainter`'s
        // text effect at whole positions, `EffectPainter2D.STRIKE_THROUGH`).
        if !self.excluded_matches.is_empty() {
            let device = window.scale_factor();
            let (offset, thickness) = text_metrics.strikeout(&cx.theme().editor_font_family, self.font_size, device);
            window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
                for &(start, end) in &self.excluded_matches {
                    for row in self.rows(start, end, first, last, bounds, text_area, false, window) {
                        let (left, right) = (row.left.trunc(), row.right.trunc());
                        let y = row.top + self.metrics.ascent as f32 - offset;
                        window
                            .paint_quad(fill(Bounds::new(point(px(left), px(y)), size(px(right - left), px(thickness))), self.colors.text));
                    }
                }
            });
        }

        // The matches' frames after the text (`paintBorderEffects`): a one pixel frame the line's
        // height around each, BOXED in the search result color, the current one ROUNDED_BOX
        // (arc 2) in the caret color on top.
        window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
            let frames = self.colors.search_result_frame.map(|color| (&self.matches[..], color, 0.));
            let text_start = f32::from(text_area.origin.x - self.scroll.x);
            let current = self.current_match.as_ref().map(|current| (std::slice::from_ref(current), self.colors.current_match_frame, 1.));
            // `EditorLivePreviewPresentation.selectionAttributes`.
            let selected = (&self.selected_matches[..], self.colors.selected_match_frame, 1.);
            let blinking = self.blinking.1.map(|color| (&self.blinking.0[..], color, 0.));
            // The lowest first (`EffectType.BOXED`).
            let boxes = self.diagnostics.iter().rev().filter_map(diagnostics::PaintedDiagnostic::boxed);
            let framed = syntax_styles.iter().filter_map(highlighting::Styled::framed);
            let framed = framed.map(|(range, color)| ([(self.document_position(range.start), self.document_position(range.end))], color));
            let boxes: Vec<_> = framed.chain(boxes).collect();
            let boxes = boxes.iter().map(|(range, color)| ((&range[..], *color, 0.), 0.));
            let frames = frames.into_iter().chain([selected]).chain(current).chain(blinking).map(|frame| (frame, 0.)).chain(boxes);
            // `EffectType.SLIGHTLY_WIDER_BOX`, which `TemplateState.getSegmentHighlighter` makes of them.
            let templates = self.templates.iter().map(|(range, color)| ((&range[..], *color, 0.), 1.));
            for ((ranges, color, radius), margin) in frames.chain(templates) {
                for &(start, mut end) in ranges {
                    // A whole line with its line break is outlined as the line alone.
                    if end == (Position { line: start.line + 1, column: 0 }) && start.column == 0 {
                        end = Position { line: start.line, column: self.document.line_len(start.line) };
                    }
                    if end.line > start.line {
                        if let Some(lines) = self.outline(start, end, first, last, bounds, text_area, window) {
                            paint_outline(lines, radius > 0., color, window);
                        }
                        continue;
                    }
                    for mut row in self.rows(start, end, first, last, bounds, text_area, false, window) {
                        // An empty match: `adjustedLogicalRangeToVisualRanges`, then `singleLineBorderEnd`.
                        let empty = row.right <= row.left;
                        if empty {
                            let left = if row.left > text_start { row.left - 1. } else { row.left };
                            (row.left, row.right) = (left, left + 2.);
                        }
                        if row.left - margin >= text_start {
                            row.left -= margin;
                        }
                        row.right += margin;
                        // `EditorLivePreviewPresentation.emptyRangeAttributes`: framed in the results' background.
                        let color = self.colors.search_result.filter(|_| empty && radius == 0.).unwrap_or(color);
                        paint_frame(row, radius, color, window);
                    }
                }
            }
        });

        self.paint_gaps(bounds, gutter.width, text_area, window);
        self.paint_carets(carets, point(text_x, line_top(0)), self.text_clip(text_area), window, cx);

        if self.thumbnail {
            return;
        }
        let depends_on_width = self.projection.is_some() || self.centered;
        if depends_on_width && bounds.size.width != self.painted.get().size.width {
            window.refresh();
        }
        let widest = {
            let shown = line_widths::Shown {
                document: &self.document,
                source: &self.source,
                view: self.projection.as_deref(),
                hints: &self.hints,
                metrics: &self.metrics,
                wraps: self.wraps,
            };
            let mut known = self.line_widths.borrow_mut();
            widths.into_iter().for_each(|(line, width)| known.insert(line, width, &shown));
            px(known.text_painted(&shown))
        };
        // `moveCaretIntoViewIfCoveredByToolWindowBelow`.
        let caret = line_height * self.caret.line as f32 - self.scroll.y;
        if caret < self.painted.get().size.height && caret > bounds.size.height && bounds.size.height > px(0.) {
            self.caret_covered.set(true);
            window.refresh();
        }
        self.painted.set(bounds);
        let (vertical, horizontal) = scroll_ranges(
            &self.document,
            &self.metrics,
            bounds,
            widest.max(self.far_caret),
            px(gutter.width),
            self.scroll,
            self.additional,
        );
        // `JBViewport.doLayout`: once the view or its content has another size, a view past the content's end moves back.
        let sizes = |range: ScrollRange| (range.content, range.viewport);
        let resized = sizes(self.vertical_range.get()) != sizes(vertical) || sizes(self.horizontal_range.get()) != sizes(horizontal);
        if resized && (self.scroll.y > vertical.max_offset() || self.scroll.x > horizontal.max_offset()) {
            self.past_end.set(true);
            window.refresh();
        }
        self.vertical_range.set(vertical);
        self.horizontal_range.set(horizontal);
    }

    /// The rows of a text range on the lines `first..last` and the one above: each line's part
    /// from the range's start or the text's start to its end, plus one column for a line break
    /// in the range (`paintStubPastLineEnd`). Backgrounds snap them to device pixels
    /// (`BackgroundOutline`); frames keep the text's fractional positions (`drawSimpleBorder`).
    #[allow(clippy::too_many_arguments)]
    /// A line number's color (`lineNumberColor`): in a diff editor whose scheme gives the diff's
    /// its own, that color over the fill a change's marker paints under the line
    /// (`getLineNumbersBackgroundColor`), mixed to an opaque color; otherwise `LINE_NUMBERS_COLOR`.
    fn line_number_color(&self, line: usize) -> Hsla {
        let Some(diff_color) = self.colors.diff_line_numbers.filter(|_| self.diff) else { return self.colors.line_numbers };
        let mut background: Option<Hsla> = None;
        for painted in &self.highlighters {
            let Some(marker) = painted.highlighter.gutter else { continue };
            if marker.start_line == marker.end_line || line < marker.start_line || line >= marker.end_line {
                continue;
            }
            let fill = match marker.gutter_mode.background {
                crate::markup::BackgroundType::None => continue,
                crate::markup::BackgroundType::Default => marker.color,
                crate::markup::BackgroundType::Ignored => marker.ignored_color,
            };
            background = Some(match background {
                Some(previous) if fill.a < 1. => jolt_ui::color_util::alpha_blending(fill, previous),
                _ => fill,
            });
        }
        let Some(background) = background else { return self.colors.line_numbers };
        if diff_color.a >= 1. {
            return diff_color;
        }
        let background =
            if background.a < 1. { jolt_ui::color_util::alpha_blending(background, self.colors.gutter_background) } else { background };
        jolt_ui::color_util::alpha_blending(diff_color, background)
    }

    /// Where something `width` wide at `x` in the gutter's own layout shows: from the gutter's
    /// left edge, or, mirrored, as far from its right edge (`setMirrorTransformIfNeeded`).
    fn gutter_x(&self, bounds: Bounds<Pixels>, x: f32, width: f32) -> Pixels {
        if self.mirrored { bounds.right() - px(x + width) } else { bounds.origin.x + px(x) }
    }

    /// The range highlighters, lowest layer first, over the caret row (`EditorPainter`'s
    /// backgrounds and line separators, the gutter's line markers): a line highlighter's background
    /// across the text area, an exact one's under its characters (an empty one a 2-pixel bar,
    /// `DiffEmptyHighlighterRenderer`), separator lines across the text area, and diff markers
    /// across the gutter (`DiffLineMarkerRenderer`).
    fn paint_highlighters(
        &self,
        bounds: Bounds<Pixels>,
        gutter: GutterLayout,
        text_area: Bounds<Pixels>,
        first: usize,
        last: usize,
        window: &mut Window,
    ) {
        use crate::markup::{BackgroundType, SeparatorPlacement, TargetArea};
        if self.highlighters.is_empty() {
            return;
        }
        let line_height = self.line_height;
        let line_y = |line: usize, start: bool| {
            let row = line_row(&self.source, self.projection.as_deref(), line, start);
            bounds.origin.y + line_height * row as f32 - self.scroll.y
        };
        let visible = |top: Pixels, bottom: Pixels| bottom >= bounds.origin.y && top <= bounds.origin.y + bounds.size.height;
        let gutter_rect = |x1: f32, x2: f32, top: Pixels, height: Pixels| {
            Bounds::new(point(self.gutter_x(bounds, x1, x2 - x1), top), size(px(x2 - x1), height))
        };

        let mut styles = BackgroundStyles::default();
        for painted in &self.highlighters {
            let highlighter = &painted.highlighter;
            let Some(color) = highlighter.background else { continue };
            let mut add = |is_exact, rows: Vec<Row>| {
                let layer = BackgroundLayer { color, layer: highlighter.layer, is_exact };
                styles.add(layer, highlighter.affected_area(&self.source), rows);
            };
            match (highlighter.target, painted.exact) {
                (TargetArea::Lines { start_line, end_line }, _) if start_line < end_line => {
                    let (top, bottom) = (line_y(start_line, true), line_y(end_line - 1, false));
                    if visible(top, bottom) {
                        let (left, right) = (f32::from(self.line_left(text_area)), f32::from(text_area.right()));
                        add(false, vec![Row { top: f32::from(top), bottom: f32::from(bottom), left, right }]);
                    }
                }
                (TargetArea::Exact { .. }, Some((start, end))) if start != end => {
                    add(true, self.rows(start, end, first, last, bounds, text_area, true, window));
                }
                _ => {}
            }
        }
        for (style, rows) in styles.from_the_bottom() {
            if style.is_exact {
                self.fill_rows(&rows, style.color, text_area, window);
                continue;
            }
            for row in rows {
                let place = Bounds::from_corners(point(px(row.left), px(row.top)), point(px(row.right), px(row.bottom)));
                window.paint_quad(fill(place, style.color));
                // It starts beside the gutter's separator (`EditorGutterComponentImpl.paintEditorBackgrounds`).
                if gutter.width > 0. {
                    let place = gutter_rect(gutter.separator_x + 1., gutter.width, px(row.top), px(row.bottom - row.top));
                    window.paint_quad(fill(place, style.color));
                }
            }
        }

        for painted in &self.highlighters {
            let highlighter = &painted.highlighter;
            // `DiffEmptyHighlighterRenderer`: a place between two characters.
            if let (Some(color), Some((start, end))) = (highlighter.background, painted.exact)
                && start == end
                && (first..last).contains(&start.line)
                && let Some(row) = self.rows(start, end, first, last, bounds, text_area, false, window).first()
            {
                window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
                    // `EditorImpl.visualPositionToXY` cuts off the part of a pixel.
                    let place = Bounds::new(point(px(row.left.floor() - 1.), px(row.top)), size(px(2.), line_height));
                    window.paint_quad(fill(place, color));
                });
            }
            // The separator line: one pixel above the line's area end, or at its start.
            if let Some(separator) = highlighter.separator {
                let y = match separator.placement {
                    SeparatorPlacement::Top => line_y(separator.line, true),
                    SeparatorPlacement::Bottom => line_y(separator.line, false) - px(1.),
                };
                let height = if separator.double { px(2.) } else { px(1.) };
                if visible(y, y + height) {
                    let line = Bounds::from_corners(point(self.line_left(text_area), y), point(text_area.right(), y + height));
                    window.paint_quad(fill(line, separator.color));
                    if separator.in_gutter && gutter.width > 0. {
                        window.paint_quad(fill(gutter_rect(gutter.separator_x, gutter.width, y, height), separator.color));
                    }
                }
            }
            if let (Some(bar), TargetArea::Lines { start_line, end_line }) = (&highlighter.area_bar, highlighter.target)
                && start_line < end_line
                && gutter.width > 0.
            {
                let (top, bottom) = (line_y(start_line, true), line_y(end_line - 1, false));
                if visible(top, bottom) {
                    let end = gutter.separator_x;
                    window.paint_quad(fill(gutter_rect(end - AREA_BAR_WIDTH, end, top, bottom - top), bar.color));
                }
            }
            // The diff marker across the gutter.
            if let Some(marker) = highlighter.gutter.filter(|_| gutter.width > 0.) {
                let (y1, y2) = if marker.start_line == marker.end_line {
                    let y = if marker.start_line == 0 { line_y(0, true) + px(1.) } else { line_y(marker.start_line - 1, false) };
                    (y, y)
                } else {
                    (line_y(marker.start_line, true), line_y(marker.end_line - 1, false))
                };
                if !visible(y1 - px(1.), y2 + px(1.)) {
                    continue;
                }
                let draw = |x1: f32, x2: f32, mode: crate::markup::PaintMode, window: &mut Window| {
                    if x1 >= x2 {
                        return;
                    }
                    let background = match mode.background {
                        BackgroundType::None => None,
                        BackgroundType::Default => Some(marker.color),
                        BackgroundType::Ignored => Some(marker.ignored_color),
                    };
                    if y2 - y1 > px(2.) {
                        if let Some(background) = background {
                            window.paint_quad(fill(gutter_rect(x1, x2, y1, y2 - y1), background));
                        }
                        // `drawChunkBorderLine` draws from `x1` to `x2` both included
                        // (`LinePainter2D`), the gutter cutting off what passes its edge.
                        let line_end = (x2 + 1.).min(gutter.width);
                        if mode.border && !marker.aligned_sides {
                            window.paint_quad(fill(gutter_rect(x1, line_end, y1, px(1.)), marker.color));
                            window.paint_quad(fill(gutter_rect(x1, line_end, y2 - px(1.), px(1.)), marker.color));
                        }
                    } else if !marker.aligned_sides {
                        // An empty range: a 2-pixel line where the lines meet.
                        let line_end = (x2 + 1.).min(gutter.width);
                        window.paint_quad(fill(gutter_rect(x1, line_end, y1 - px(1.), px(2.)), marker.color));
                    }
                };
                // Not in the annotations' area, which is the gutter's first.
                let left = gutter.annotations_width;
                if marker.editor_mode == marker.gutter_mode {
                    draw(left, gutter.width, marker.gutter_mode, window);
                } else {
                    let outline = gutter.separator_x;
                    draw(outline, gutter.width, marker.editor_mode, window);
                    draw(left, outline, marker.gutter_mode, window);
                }
            }
        }
    }

    /// A range's part of each line. Those to be filled are at whole pixels, and end at the side of the editor where the range goes
    /// on past the line's end, unless they hug the text (`paintAfterLineEnd`).
    fn rows(
        &self,
        start: Position,
        end: Position,
        first: usize,
        last: usize,
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        filled: bool,
        window: &Window,
    ) -> Vec<Row> {
        let scale = window.scale_factor();
        let snap = |value: f32| if filled { snap(value, scale) } else { value };
        let line_height = self.line_height;
        let text_x = text_area.origin.x - self.scroll.x;
        let mut rows = Vec::new();
        // The sticky lines panel shows no neighbor line, which the shape would go on in.
        let (from, to) = if self.sticky { (first, last.max(1) - 1) } else { (first.saturating_sub(1), last) };
        for line in start.line.max(from)..=end.line.min(to) {
            if line >= self.document.line_count() {
                break;
            }
            if self.projection.as_ref().is_some_and(|view| view.is_empty_row(line)) {
                continue;
            }
            let (display, shaped) = self.measured_line(line, text_area.size.width, window);
            let from = if line == start.line { start.column } else { 0 };
            // The sign of a wrap isn't the text's.
            let text_end = || self.projection.as_ref().map_or_else(|| self.document.line_len(line), |view| view.row_end(line).0.column);
            let to = if line == end.line { end.column } else { text_end() };
            // `paintSelectionAfterLineEnd`: not on the sticky lines panel, where only the stub shows that a range goes on.
            let goes_on = line < end.line && !(self.sticky && !self.hugs);
            let stub = if goes_on { self.metrics.stub_width } else { 0. };
            // From after the hints at the range's start to before those at its end.
            let left = if line == start.line && start < end {
                display.x_past_hints(from, &shaped, &self.metrics)
            } else {
                display.x_for_column(from, &shaped, &self.metrics)
            };
            let right = if line < end.line {
                display.x_past_hints(to, &shaped, &self.metrics)
            } else {
                display.x_for_column(to, &shaped, &self.metrics)
            };
            let (left, mut right) = (f32::from(text_x + left), f32::from(text_x + right) + stub);
            if filled && !self.hugs && goes_on {
                right = right.max(f32::from(text_area.right()));
            }
            let top = f32::from(bounds.origin.y + line_height * line as f32 - self.scroll.y);
            rows.push(Row { top: snap(top), bottom: snap(top + f32::from(self.line_height)), left: snap(left), right: snap(right) });
        }
        rows
    }

    /// Where the text is cut off. A mirrored editor's text starts past the vertical bar's width, an inset of its component,
    /// but goes on under the bar once it is scrolled sideways.
    fn text_clip(&self, text_area: Bounds<Pixels>) -> Bounds<Pixels> {
        let inset = if self.mirrored { self.mirrored_inset } else { px(0.) };
        Bounds::from_corners(point(text_area.origin.x - inset, text_area.origin.y), text_area.bottom_right())
    }

    /// Where the backgrounds of whole lines start: with the text.
    fn line_left(&self, text_area: Bounds<Pixels>) -> Pixels {
        (text_area.origin.x - self.scroll.x).max(self.text_clip(text_area).origin.x)
    }

    /// The lenses in a row.
    fn lens_row(&self, row: usize) -> Option<&code_lens::LensRow> {
        self.lenses.as_ref()?.rows.iter().find(|shown| shown.row == row)
    }

    /// What is selected in the lines `lines` or goes on from there, in the text's order.
    fn selected_spans(&self, lines: std::ops::Range<usize>) -> Vec<Span> {
        let mut spans = self.other_selections.clone();
        match (self.selection, self.block) {
            (Some(_), Some(block)) => {
                spans.extend((block.first.max(lines.start.saturating_sub(1))..=block.last.min(lines.end)).map(|line| {
                    let place = |column| crate::column::position(&self.document, line, column);
                    (place(block.left), place(block.right))
                }))
            }
            (selection, _) => spans.extend(selection),
        }
        spans.sort();
        spans
    }

    /// Where the pointer is at a character that the caret has selected (`EditorImpl.getDefaultCursor`): what is right of a line
    /// belongs to its end.
    fn selected_places(
        &self,
        lines: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &Window,
    ) -> Vec<Bounds<Pixels>> {
        let Some((start, end)) = self.selection.map(|selection| match self.block {
            Some(block) => {
                let place = |column| crate::column::position(&self.document, self.caret.line, column);
                (place(block.left), place(block.right))
            }
            None => selection,
        }) else {
            return Vec::new();
        };
        let text_x = text_area.origin.x - self.scroll.x;
        let mut places = Vec::new();
        for line in start.line.max(lines.start)..(end.line + 1).min(lines.end).min(self.document.line_count()) {
            let (display, shaped) = self.measured_line(line, text_area.size.width, window);
            // Half of a character belongs to the place after it.
            let middle = |column: usize| {
                let x = |column| display.x_for_column(column, &shaped, &self.metrics);
                text_x + (x(column - 1) + x(column)) / 2.
            };
            let left = if line == start.line && start.column > 0 { middle(start.column) } else { text_area.origin.x };
            let right = match end.column {
                _ if line < end.line => text_area.right(),
                0 => continue,
                column => middle(column),
            };
            let top = bounds.origin.y + self.line_height * line as f32 - self.scroll.y;
            places.push(Bounds::from_corners(point(left, top), point(right, top + self.line_height)));
        }
        places
    }

    /// `isBlockInlayInSelection`: whether a row above a line is between the first and the last line selected.
    fn is_row_selected(&self, row: usize) -> bool {
        let selected = self.selection.into_iter().chain(self.other_selections.iter().copied());
        selected.into_iter().any(|(start, end)| {
            let last = match (&self.projection, end.column) {
                (Some(view), 0) => view.next_row(end.line, true),
                _ => Some(end.line),
            };
            start != end && start.line <= row && last.is_some_and(|last| row < last)
        })
    }

    /// `paintBetweenLines`: the selection in the rows above lines, from the text's left to past what is there, or to the side.
    fn select_rows_between(
        &self,
        selection: &mut Vec<Row>,
        rows: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &Window,
    ) {
        let snap = |value: f32| snap(value, window.scale_factor());
        let left = f32::from(text_area.origin.x - self.scroll.x);
        let side = f32::from(text_area.right());
        let lenses = self.lenses.iter().flat_map(|lenses| &lenses.rows).filter(|shown| rows.contains(&shown.row));
        let lenses = lenses.map(|shown| (shown.row, left + shown.right()));
        // A gap goes on to the side.
        for (row, right) in lenses.chain(self.gap_rows(rows.clone()).map(|row| (row, side))) {
            if self.block.is_none() && self.is_row_selected(row) {
                let top = f32::from(bounds.origin.y + self.line_height * row as f32 - self.scroll.y);
                let right = if self.hugs { right + self.metrics.stub_width } else { side };
                let bottom = top + f32::from(self.line_height);
                selection.push(Row { top: snap(top), bottom: snap(bottom), left: snap(left), right: snap(right) });
            }
        }
        selection.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
    }

    /// The outline of a range over several lines, or none while it is out of view (`EditorPainter.paintBorderEffect`).
    fn outline(
        &self,
        start: Position,
        end: Position,
        first: usize,
        last: usize,
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &Window,
    ) -> Option<Outline> {
        if end.line < first || start.line > last {
            return None;
        }
        let row = |line| self.rows(start, end, line + usize::from(line > start.line), line, bounds, text_area, false, window).pop();
        let (leading, trailing) = (row(start.line)?, row(end.line)?);
        // `adjustedLogicalRangeToVisualRanges`: the lines are drawn inside the range, unless it is empty.
        let inside = |left: f32, right: f32| if left == right { (left - 1., right) } else { (left, right - 1.) };
        // `rows` ends a line that goes on with its line break.
        let stub = self.metrics.stub_width;
        let min_x = f32::from(text_area.origin.x - self.scroll.x);
        let leading_range = inside(leading.left, leading.right - stub);
        // The last row's part starts at its text, after a soft wrap's sign (`visualLineToOffset`).
        let x_of = |line: usize, column: usize| {
            let (display, shaped) = self.measured_line(line, text_area.size.width, window);
            min_x + f32::from(display.x_for_column(column, &shaped, &self.metrics))
        };
        let indent = self.wrap_columns(end.line).first().filter(|columns| columns.start == 0).map(|columns| columns.end);
        let trailing_left = indent.map_or(trailing.left, |column| x_of(end.line, column).min(trailing.right));
        let mut trailing_range = inside(trailing_left, trailing.right);
        // An empty range at the text's start goes the other way.
        if trailing.left == trailing.right && trailing.left <= min_x {
            trailing_range = (trailing.left, trailing.right + 1.);
        }
        // `XCorrector.maxX`: the widest line but the last, of those in view, with the sign of a soft wrap at its end
        // (`EditorSizeManager.calculateLineWidth`).
        let lines = start.line.max(first)..(end.line - 1).min(last) + 1;
        let widths = lines.map(|line| (x_of(line, self.document.line_len(line)) - min_x).trunc());
        let widest = widths.map(|width| min_x + width - 1.).fold(leading_range.1, f32::max);
        Some(Outline {
            leading: (leading_range.0, leading.top),
            trailing: (trailing_range.0, trailing_range.1, trailing.top),
            min_x,
            max_x: widest.max(trailing_range.1),
            inner_lines: end.line > start.line + 1,
            line_height: f32::from(self.line_height) - 1.,
        })
    }

    /// Fills rows as rounded shapes (`BackgroundOutline`), clipped to the text area.
    fn fill_rows(&self, rows: &[Row], color: Hsla, text_area: Bounds<Pixels>, window: &mut Window) {
        let radius = if self.rounded { corner_radius(self.metrics.line_height as f32) } else { 0. };
        window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| {
            // One path, so that holes stay empty.
            let mut path = gpui::PathBuilder::fill();
            let shapes = shapes(rows);
            for shape in &shapes {
                for segment in rounded(shape, radius) {
                    match segment {
                        Segment::Move((x, y)) => path.move_to(point(px(x), px(y))),
                        Segment::Line((x, y)) => path.line_to(point(px(x), px(y))),
                        Segment::Quad { to, control } => path.curve_to(point(px(to.0), px(to.1)), point(px(control.0), px(control.1))),
                    }
                }
                path.close();
            }
            if !shapes.is_empty()
                && let Ok(path) = path.build()
            {
                window.paint_path(path, color);
            }
        });
    }

    /// A line as it is measured, in one font and color.
    fn measured_line(&self, line: usize, width: Pixels, window: &Window) -> (DisplayLine, LaidOut) {
        let display = self.display_line(line, width);
        let run = TextRun {
            len: display.text.len(),
            font: self.font.clone(),
            color: self.colors.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = display.shape(self.font_size, &[run], &self.font, window);
        (display, shaped)
    }

    /// A line and the hints in it.
    fn display_line(&self, line: usize, width: Pixels) -> DisplayLine {
        let gaps = self.hints.gaps(line, &self.source, &self.document, self.projection.as_deref());
        DisplayLine::new(&self.document, line, self.scroll.x, width, &self.metrics, gaps)
    }

    fn shape(&self, text: SharedString, font_size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
        let run = TextRun { len: text.len(), font: self.font.clone(), color, background_color: None, underline: None, strikethrough: None };
        window.text_system().shape_line(text, font_size, &[run], None)
    }
}

/// The vertical and horizontal scroll ranges (`EditorSizeManager.getPreferredSize`): the lines and
/// `VIRTUAL_LINES` more, the widest line and `ADDITIONAL_COLUMNS` more.
fn scroll_ranges(
    document: &Document,
    metrics: &EditorMetrics,
    bounds: Bounds<Pixels>,
    widest: Pixels,
    gutter_width: Pixels,
    scroll: Point<Pixels>,
    (additional_lines, additional_columns): (f32, f32),
) -> (ScrollRange, ScrollRange) {
    let line_height = metrics.line_height_px();
    let vertical = ScrollRange {
        content: line_height * (document.line_count() as f32 + additional_lines),
        viewport: bounds.size.height,
        offset: scroll.y,
    };
    let horizontal = ScrollRange {
        content: px((f32::from(widest) + additional_columns * metrics.space_width).trunc()),
        viewport: (bounds.size.width - gutter_width).max(px(0.)),
        offset: scroll.x,
    };
    (vertical, horizontal)
}

/// The lines around a range over several lines: where its first line starts and its top, where its last line starts and
/// ends and its top, and the sides of the lines between.
struct Outline {
    leading: (f32, f32),
    trailing: (f32, f32, f32),
    min_x: f32,
    max_x: f32,
    inner_lines: bool,
    /// The line height less the line drawn.
    line_height: f32,
}

/// `EditorPainter.paintBorderEffect` over several lines; `rounded` leaves the corners out (`UIUtil.drawLinePickedOut`).
fn paint_outline(outline: Outline, rounded: bool, color: Hsla, window: &mut Window) {
    let Outline { leading: (start, leading_top), trailing: (last_start, last_end, trailing_top), .. } = outline;
    let Outline { min_x, max_x, inner_lines, line_height, .. } = outline;
    let mut line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        let (x1, x2) = (x1.trunc(), x2.trunc());
        let picked = if rounded { 1. } else { 0. };
        let (dx, dy) = if x1 == x2 { (0., picked) } else { (picked, 0.) };
        let (left, right) = (x1.min(x2) + dx, x1.max(x2) - dx);
        let (mut top, mut bottom) = (y1.min(y2) + dy, y1.max(y2) - dy);
        // `LinePainter2D` takes a line's ends in either order.
        if bottom < top {
            std::mem::swap(&mut top, &mut bottom);
        }
        let (left, right) = (left.min(right), left.max(right));
        window.paint_quad(fill(Bounds::new(point(px(left), px(top)), size(px(right - left + 1.), px(bottom - top + 1.))), color));
    };
    let leading_bottom = leading_top + line_height;
    let trailing_bottom = trailing_top + line_height;
    let left_gap = start - if inner_lines { min_x } else { last_start };
    let adjust = if left_gap == 0. {
        2.
    } else if left_gap > 0. {
        1.
    } else {
        0.
    };
    line(start, leading_bottom + adjust, start, leading_top);
    line(start, leading_top, max_x, leading_top);
    line(max_x, leading_top, max_x, trailing_top - 1.);
    line(max_x, trailing_top - 1., last_end, trailing_top - 1.);
    // Without a step at the right the side goes on.
    line(last_end, trailing_top + if max_x == last_end { -2. } else { -1. }, last_end, trailing_bottom);
    line(last_end, trailing_bottom, last_start, trailing_bottom);
    line(last_start, trailing_bottom, last_start, trailing_top);
    let mut left = last_start;
    if inner_lines {
        if last_start != min_x {
            line(last_start, trailing_top, last_start, trailing_top - 1.);
            line(last_start, trailing_top - 1., min_x, trailing_top - 1.);
            line(min_x, trailing_top - 1., min_x, leading_bottom + 1.);
        } else {
            line(min_x, trailing_top, min_x, leading_bottom + 1.);
        }
        left = min_x;
    }
    if left < start {
        line(left, leading_bottom + 1., start, leading_bottom + 1.);
    } else {
        line(left, leading_bottom + 1., left, leading_bottom);
        line(left, leading_bottom, start, leading_bottom);
    }
}

/// `EditorPainter.getBorderShape`: a one pixel frame inside `row`, its outer corners rounded by
/// `radius` (a `RoundRectangle2D` with arc 2 for ROUNDED_BOX), filled even-odd and antialiased at
/// the text's fractional positions (gpui snaps quads to pixels).
fn paint_frame(row: Row, radius: f32, color: Hsla, window: &mut Window) {
    let (left, top, right, bottom) = (row.left, row.top, row.right, row.bottom);
    if right - left <= 0. || bottom - top <= 0. {
        return;
    }
    let p = |x: f32, y: f32| point(px(x), px(y));
    let mut path = gpui::PathBuilder::fill();
    let r = radius.min((right - left) / 2.).min((bottom - top) / 2.);
    path.move_to(p(left + r, top));
    path.line_to(p(right - r, top));
    path.curve_to(p(right, top + r), p(right, top));
    path.line_to(p(right, bottom - r));
    path.curve_to(p(right - r, bottom), p(right, bottom));
    path.line_to(p(left + r, bottom));
    path.curve_to(p(left, bottom - r), p(left, bottom));
    path.line_to(p(left, top + r));
    path.curve_to(p(left + r, top), p(left, top));
    path.close();
    if right - left > 2. && bottom - top > 2. {
        path.move_to(p(left + 1., top + 1.));
        path.line_to(p(right - 1., top + 1.));
        path.line_to(p(right - 1., bottom - 1.));
        path.line_to(p(left + 1., bottom - 1.));
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The same gutter layout for painting, scrolling, and hit testing.
fn gutter_layout(
    largest_number: usize,
    embedded: bool,
    line_numbers: bool,
    annotations: Annotations,
    icons: f32,
    gap_after_icons: bool,
    (font_size, scale): (Pixels, crate::gutter::GutterScale),
    cx: &App,
) -> GutterLayout {
    if embedded {
        return GutterLayout::none();
    }
    if line_numbers {
        GutterLayout::with_icons_area(line_number_width(largest_number, font_size, cx), annotations, icons, gap_after_icons, scale)
    } else {
        GutterLayout::without_line_numbers(annotations, icons, gap_after_icons, scale)
    }
}

/// `getFontForLineNumbers`.
fn line_number_font_size(font_size: Pixels) -> Pixels {
    (font_size + px(LINE_NUMBER_FONT_SIZE_DELTA.count() as f32)).max(px(1.))
}

/// `calcLineNumbersAreaWidth`.
fn line_number_width(number: usize, font_size: Pixels, cx: &App) -> f32 {
    let theme = cx.theme();
    let size = line_number_font_size(font_size);
    let text_system = cx.text_system();
    let id = text_system.resolve_font(&theme.editor_font());
    let digits = number.to_string();
    string_width(digits.chars().map(|ch| text_system.advance(id, size, ch).map(|a| f32::from(a.width)).unwrap_or(0.)).sum())
}

/// The columns laid out of a line with `len` characters: all, or the visible ones of a long line.
fn shown_columns(len: usize, scroll_x: Pixels, width: Pixels, metrics: &EditorMetrics) -> (usize, usize) {
    if len <= LONG_LINE {
        return (0, len);
    }
    let first = (f32::from(scroll_x) / metrics.space_width).floor() as usize;
    let count = (f32::from(width) / metrics.space_width).ceil() as usize + 1;
    (first, first + count)
}

/// A line as displayed: tabs expanded to the next tab stop. Long lines keep only the visible
/// columns, starting at `x`.
struct DisplayLine {
    text: String,
    /// Where the text starts, from the line start.
    x: Pixels,
    /// The first character of the source line in `text`.
    first_column: usize,
    /// The byte offset in `text` of each source character from `first_column`, and the end.
    starts: Vec<usize>,
    /// Where characters are shown by their codes, in `text`.
    codes: Vec<std::ops::Range<usize>>,
    brackets: Brackets,
    /// The tabs in `text` with other text before them, and the widths of a space and a tab.
    tabs: Vec<std::ops::Range<usize>>,
    space_width: f32,
    tab_width: f32,
    long: bool,
    gaps: Gaps,
    letter_spacing: f32,
}

/// A part of a line's text.
struct Piece {
    /// Where it starts in the text and in the line.
    start: usize,
    x: Pixels,
    width: Pixels,
    line: ShapedLine,
    of: PieceOf,
}

#[derive(Clone, Copy, PartialEq)]
enum PieceOf {
    Text,
    /// A character shown by its code, with the brackets around it in their color.
    Code(Brackets, Hsla),
    Tab,
}

/// A line's text laid out: the pieces between its hints, the characters shown by their codes and tabs.
struct LaidOut {
    pieces: Vec<Piece>,
    /// The pieces to paint, where the letters are spaced and so not at the left of their cells.
    drawn: Vec<ShapedLine>,
    width: Pixels,
    /// From which byte on, and how much, a wrapped row's text is moved to start at a whole pixel. What is before isn't drawn.
    moved: (usize, Pixels),
}

impl LaidOut {
    /// Paints it from `x` on, over the baseline at `y`.
    fn paint(&self, x: Pixels, y: i32, metrics: &FontMetrics, window: &mut Window, cx: &mut App) {
        for (i, piece) in self.pieces.iter().enumerate() {
            let x = x + piece.x + self.moved.1;
            let line = self.drawn.get(i).unwrap_or(&piece.line);
            line.paint(point(x, metrics.top_for_baseline(y)), metrics.line_height(), TextAlign::Left, None, window, cx).ok();
            if let PieceOf::Code(brackets, color) = piece.of {
                brackets.paint(point(x, px(y as f32)), piece.width, color, window);
            }
        }
    }

    /// The x of a byte of the text, before or after the hints there.
    fn x_for_index(&self, index: usize, past_hints: bool) -> Pixels {
        let after = self.pieces.partition_point(|piece| if past_hints { piece.start <= index } else { piece.start < index });
        let piece = &self.pieces[after.saturating_sub(1)];
        let moved = if index >= self.moved.0 { self.moved.1 } else { px(0.) };
        let within = match index - piece.start {
            0 => px(0.),
            _ if piece.of != PieceOf::Text => piece.width,
            within => piece.line.x_for_index(within),
        };
        piece.x + within + moved
    }
}

/// The runs of `text[from..to]`.
fn runs_within(runs: &[TextRun], from: usize, to: usize) -> Vec<TextRun> {
    let mut start = 0;
    let parts = runs.iter().filter_map(|run| {
        let range = start.max(from)..(start + run.len).min(to);
        start += run.len;
        (range.start < range.end || run.len == 0).then(|| TextRun { len: range.end.saturating_sub(range.start), ..run.clone() })
    });
    let parts: Vec<_> = parts.collect();
    if parts.is_empty() { runs.first().map(|run| TextRun { len: 0, ..run.clone() }).into_iter().collect() } else { parts }
}

impl DisplayLine {
    fn new(document: &Document, line: usize, scroll_x: Pixels, width: Pixels, metrics: &EditorMetrics, gaps: Gaps) -> Self {
        let len = document.line_len(line);
        let long = len > LONG_LINE;
        let (first_column, end) = shown_columns(len, scroll_x, width, metrics);
        let source = document.line_slice(line, first_column, end);
        let mut text = String::with_capacity(source.len());
        let mut starts = Vec::with_capacity(source.len() + 1);
        let (mut codes, mut tabs) = (Vec::new(), Vec::new());
        let (mut column, tab) = (0, document.tab_size());
        let mut before = None;
        let mut rest = source.chars().peekable();
        while let Some(ch) = rest.next() {
            starts.push(text.len());
            let code = special_characters::shown_as(ch, before.replace(ch), rest.peek().copied());
            if ch == '\t' {
                let spaces = tab - column % tab;
                // Tabs after nothing but blanks are as wide as their spaces.
                let is_after_text = gaps.first().is_some_and(|gap| gap.column < first_column + starts.len());
                if is_after_text || text.bytes().any(|byte| byte != b' ') {
                    tabs.push(text.len()..text.len() + spaces);
                }
                text.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            } else {
                match code {
                    Some(code) => {
                        codes.push(text.len()..text.len() + code.len());
                        text.push_str(code);
                    }
                    None => text.push(ch),
                }
                column += 1;
            }
        }
        starts.push(text.len());
        let x = px(first_column as f32 * metrics.space_width);
        let brackets = Brackets::new(metrics);
        let (letter_spacing, space_width) = (metrics.letter_spacing, metrics.space_width);
        let tab_width = tab as f32 * space_width;
        Self { text, x, first_column, starts, codes, brackets, tabs, space_width, tab_width, long, gaps, letter_spacing }
    }

    /// Where a wrapped row's text starts in `text`, and its place.
    fn row_start(&self) -> Option<(usize, f32)> {
        let (column, x) = self.gaps.text_start.filter(|_| self.first_column == 0)?;
        Some((*self.starts.get(column)?, x))
    }

    /// Lays the text out, a wrapped row's from its place on. Codes are in the `plain` font.
    fn shape(&self, size: Pixels, runs: &[TextRun], plain: &Font, window: &Window) -> LaidOut {
        let mut shaped = self.shape_pieces(size, runs, plain, window);
        if let Some((from, x)) = self.row_start() {
            let by = px(x) - shaped.x_for_index(from, false);
            shaped.moved = (from, by);
            shaped.width += by;
        }
        shaped
    }

    /// Lays the text out, apart where hints, codes and tabs are.
    fn shape_pieces(&self, size: Pixels, runs: &[TextRun], plain: &Font, window: &Window) -> LaidOut {
        let spacers = (self.letter_spacing != 0.).then(|| Spacers::of(runs.iter().map(|run| &run.font), size, window));
        let mut drawn = Vec::new();
        let mut spaced = |line: ShapedLine, spaces: bool| {
            let Some(spacers) = &spacers else { return line };
            match letter_spacing::space_out(&line, self.letter_spacing, spacers).filter(|_| spaces) {
                Some(spaced) => {
                    drawn.push(spaced.drawn);
                    spaced.cells
                }
                None => {
                    drawn.push(line.clone());
                    line
                }
            }
        };
        if self.gaps.is_empty() && self.codes.is_empty() && self.tabs.is_empty() {
            let line = spaced(window.text_system().shape_line(self.text.clone().into(), size, runs, None), true);
            let (width, piece) = (line.width, Piece { start: 0, x: px(0.), width: line.width, line, of: PieceOf::Text });
            return LaidOut { width, pieces: vec![piece], drawn, moved: Default::default() };
        }
        // Where the text is parted, and by how much.
        let hints = self.gaps.iter().map(|gap| (self.starts[gap.column.min(self.starts.len() - 1)], Some(gap.width)));
        let row_start = self.row_start();
        let others = self.codes.iter().chain(&self.tabs).flat_map(|part| [(part.start, None), (part.end, None)]);
        let mut parts: Vec<_> = hints.chain(others).chain(row_start.map(|(at, _)| (at, None))).collect();
        parts.sort_by_key(|(at, _)| *at);
        let mut pieces: Vec<Piece> = Vec::new();
        let (mut from, mut x) = (0, px(0.));
        let mut row_x = self.x;
        let is_one = |of: &[std::ops::Range<usize>], from| of.binary_search_by_key(&from, |part| part.start).is_ok();
        let mut add = |from: usize, to: usize, x: Pixels, row_x: Pixels| {
            let mut runs = runs_within(runs, from, to);
            if to > from && is_one(&self.tabs, from) {
                let line = window.text_system().shape_line(self.text[from..to].to_owned().into(), size, &runs, None);
                let at = f32::from(row_x + x);
                let stop = next_tab_stop(at, self.space_width, self.tab_width);
                pieces.push(Piece { start: from, x, width: px(stop - at), line: spaced(line, false), of: PieceOf::Tab });
            } else if to == from || !is_one(&self.codes, from) {
                let line = spaced(window.text_system().shape_line(self.text[from..to].to_owned().into(), size, &runs, None), true);
                pieces.push(Piece { start: from, x, width: line.width, line, of: PieceOf::Text });
            } else {
                runs.iter_mut().for_each(|run| run.font = plain.clone());
                let color = runs[0].color;
                let line = spaced(window.text_system().shape_line(self.text[from..to].to_owned().into(), size, &runs, None), false);
                // `calculateCodeWidth`.
                let width = px(string_width(f32::from(line.width)));
                pieces.push(Piece { start: from, x, width, line, of: PieceOf::Code(self.brackets, color) });
            }
            x + pieces[pieces.len() - 1].width
        };
        for parted in parts.chunk_by(|a, b| a.0 == b.0) {
            let (to, hints) = (parted[0].0, parted.iter().filter_map(|(_, width)| *width));
            // The caret has a place before hints, also at the line start.
            if to > from || parted.iter().any(|(_, width)| width.is_some()) {
                x = add(from, to, x, row_x);
            }
            if let Some((_, start)) = row_start.filter(|(at, _)| *at == to) {
                row_x = px(start) - x;
            }
            (from, x) = (to, x + px(hints.sum()));
        }
        x = add(from, self.text.len(), x, row_x);
        LaidOut { pieces, width: x, drawn, moved: Default::default() }
    }

    /// The hints and where each starts, from the line start.
    fn placed_gaps<'a>(&'a self, shaped: &'a LaidOut, metrics: &'a EditorMetrics) -> impl Iterator<Item = (Gap, Pixels)> + 'a {
        self.gaps.chunk_by(|a, b| a.column == b.column).flat_map(move |gaps| {
            let mut x = self.x_for_column(gaps[0].column, shaped, metrics);
            gaps.iter().map(move |gap| {
                let left = x;
                x += px(gap.width);
                (*gap, left)
            })
        })
    }

    /// The x of the caret before `column` and the hints there, from the line start.
    fn x_for_column(&self, column: usize, shaped: &LaidOut, metrics: &EditorMetrics) -> Pixels {
        self.x(column, false, shaped, metrics)
    }

    /// The x after the hints at `column`.
    fn x_past_hints(&self, column: usize, shaped: &LaidOut, metrics: &EditorMetrics) -> Pixels {
        self.x(column, true, shaped, metrics)
    }

    fn x(&self, column: usize, past_hints: bool, shaped: &LaidOut, metrics: &EditorMetrics) -> Pixels {
        if self.long && (column < self.first_column || column >= self.first_column + self.starts.len()) {
            return px(column as f32 * metrics.space_width);
        }
        let index = self.starts[(column - self.first_column).min(self.starts.len() - 1)];
        let virtual_spaces = column.saturating_sub(self.first_column + self.starts.len() - 1);
        self.x + shaped.x_for_index(index, past_hints || virtual_spaces > 0) + px(virtual_spaces as f32 * metrics.space_width)
    }

    /// The column nearest to `x`, from the line start, and how many of the hints there are left of it.
    fn column_for_x(&self, x: Pixels, shaped: &LaidOut) -> (usize, usize) {
        let x = x - self.x - shaped.moved.1;
        for (index, Piece { start, x: left, width, line, of }) in shaped.pieces.iter().enumerate() {
            let next = shaped.pieces.get(index + 1);
            let within = match of {
                PieceOf::Text => jolt_ui::text_metrics::closest_index(line, x - *left),
                // `xToVisualColumn` of `SpecialCharacterFragment` and `TabFragment`.
                _ if x - *left <= *width / 2. => 0,
                _ => line.len(),
            };
            let at = self.column_of(start + within);
            let Some(Piece { start: next_start, x: next_left, .. }) = next else {
                let past = if index > 0 && at == self.column_of(*start) { self.gaps_at(at) } else { 0 };
                return (at, past);
            };
            let end = *left + *width;
            if x < end {
                let past = if index > 0 && at == self.column_of(*start) && start != next_start { self.gaps_at(at) } else { 0 };
                return (at, past);
            }
            if x < *next_left {
                // Each hint is as a character: nearer to its left side or its right.
                let column = self.column_of(*next_start);
                let mut edge = end;
                let gaps = self.gaps.iter().filter(|gap| gap.column == column);
                let past = gaps.take_while(|gap| {
                    let middle = edge + px(gap.width / 2.);
                    edge += px(gap.width);
                    x >= middle
                });
                return (column, past.count());
            }
        }
        (self.first_column, 0)
    }

    /// The code that the character at `column` is shown by.
    fn code_at(&self, column: usize) -> Option<&str> {
        let start = *self.starts.get(column.checked_sub(self.first_column)?)?;
        let at = self.codes.binary_search_by_key(&start, |code| code.start).ok()?;
        Some(&self.text[self.codes[at].clone()])
    }

    fn gaps_at(&self, column: usize) -> usize {
        self.gaps.iter().filter(|gap| gap.column == column).count()
    }

    /// The column nearest to a byte of the text.
    fn column_of(&self, index: usize) -> usize {
        let next = self.starts.partition_point(|&start| start < index);
        let column = match next {
            0 => 0,
            next if next < self.starts.len() && self.starts[next] == index => next,
            next if next >= self.starts.len() => self.starts.len() - 1,
            // Inside an expanded tab: the nearer side.
            next => {
                if index - self.starts[next - 1] <= self.starts[next] - index {
                    next - 1
                } else {
                    next
                }
            }
        };
        self.first_column + column
    }
}

/// A line laid out as plain text around `x`.
fn plain_line(
    document: &Document,
    line: usize,
    x: Pixels,
    metrics: &EditorMetrics,
    font: gpui::Font,
    size: Pixels,
    gaps: Gaps,
    window: &Window,
) -> (DisplayLine, LaidOut) {
    let display = DisplayLine::new(document, line, x, px(0.), metrics, gaps);
    let run = TextRun {
        len: display.text.len(),
        font: font.clone(),
        color: hsla(jolt_theme::Color::from_rgb(0)),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = display.shape(size, &[run], &font, window);
    (display, shaped)
}

/// Where a column of a line starts, from the text's left.
fn x_for_column(
    document: &Document,
    line: usize,
    column: usize,
    metrics: &EditorMetrics,
    font: gpui::Font,
    size: Pixels,
    gaps: Gaps,
    window: &Window,
) -> Pixels {
    let (display, shaped) = plain_line(document, line, px(column as f32 * metrics.space_width), metrics, font, size, gaps, window);
    display.x_for_column(column, &shaped, metrics)
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.document.utf16_to_char(range.start);
        let end = self.document.utf16_to_char(range.end);
        *adjusted = Some(self.document.char_to_utf16(start)..self.document.char_to_utf16(end));
        Some(self.document.text(start, end))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let (start, end) = self.selected_chars();
        let reversed = start != end && self.caret_offset() == start;
        Some(UTF16Selection { range: self.document.char_to_utf16(start)..self.document.char_to_utf16(end), reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.marked.map(|(start, end)| self.document.char_to_utf16(start)..self.document.char_to_utf16(end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<std::ops::Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if range.is_none() && self.marked.is_none() {
            // Tab, Enter and the like only do what an action does for them (`UIUtil.isReallyTypedEvent`).
            if text.len() == 1 && text.chars().all(|character| character.is_ascii_control()) {
                return;
            }
            return self.type_text(text, window, cx);
        }
        if self.refuses_as_viewer(cx) {
            return;
        }
        if self.is_write_protected() {
            return self.ask_for_access(true, cx);
        }
        self.replace_typed(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        new_selected_range: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuses_as_viewer(cx) {
            return;
        }
        if self.is_write_protected() {
            return self.ask_for_access(true, cx);
        }
        if range.is_none() && self.marked.is_none() {
            self.fill_virtual_space(true, cx);
        }
        let (start, end) = match range {
            Some(range) => (self.document.utf16_to_char(range.start), self.document.utf16_to_char(range.end)),
            None => self.marked.unwrap_or_else(|| self.selected_chars()),
        };
        self.edit(start, end, new_text, true, cx);
        let length = new_text.chars().count();
        self.marked = (length > 0).then_some((start, start + length));
        if let Some(selected) = new_selected_range {
            // The selected range is in UTF-16 units of the new text.
            let to_chars = |utf16: usize| {
                let mut units = 0;
                new_text
                    .chars()
                    .take_while(|ch| {
                        units += ch.len_utf16();
                        units <= utf16
                    })
                    .count()
            };
            let caret = self.position_of(start + to_chars(selected.end));
            self.anchor = (selected.start != selected.end).then(|| self.position_of(start + to_chars(selected.start)));
            self.move_caret(caret, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where an input method puts its candidate window: the start of the range.
        let position = self.position_of(self.document.utf16_to_char(range_utf16.start));
        let position = self.projection(cx).map_or(position, |view| view.visual(position));
        let metrics = self.metrics(cx);
        let gutter = self.gutter(cx);
        let x = self.text_left(element_bounds, &gutter, cx) + px(self.x_of_shown(position, cx)) - self.scroll.x;
        let y = element_bounds.origin.y + metrics.line_height_px() * position.line as f32 - self.scroll.y;
        Some(Bounds::new(point(x, y), size(px(metrics.space_width), metrics.line_height_px())))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let position = self.position_at(point, window, cx);
        Some(self.document.char_to_utf16(self.char_index(position)))
    }
}

/// `FontPreferences.DEFAULT_FONT_SIZE`, with JetBrains Mono.
const DEFAULT_FONT_SIZE: f32 = 13.;
