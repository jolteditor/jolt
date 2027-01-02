//! The text editor, ported from IntelliJ's editor: documents, line metrics, the gutter and the
//! painting of text, line numbers and caret. Language features come from language servers.

pub mod annotation;
mod auto_indent;
pub mod box_editor;
mod column;
pub mod command_completion;
pub mod completion_statistics;
pub mod diff_line_separator;
mod editor;
mod error_stripe;
mod extend_selection;
pub mod feature_usage;
#[cfg(feature = "debug-port")]
pub use error_stripe::AnimationTrace;
pub use jolt_text::charset;
mod background_styles;
mod braces;
mod breadcrumbs_panel;
pub use breadcrumbs_panel::BreadcrumbsPanel;
mod char_widths;
pub mod code_style;
mod comments;
pub mod gutter;
pub mod letter_spacing;
mod line_actions;
mod line_joining;
pub mod line_status;
pub mod live_templates;
use jolt_markdown::blocks as markdown_blocks;
mod markdown_styling;
pub mod markup;
pub mod metrics;
mod pasting;
pub mod postfix;
mod range_marker;
pub mod replacement;
mod rich_copy;
mod search_bar;
pub mod search_component;
pub mod search_context;
pub mod selection_outline;
pub mod settings;
mod smart_keys;
mod special_characters;
mod statement_completion;
mod statement_moving;
pub mod surrounding;
mod text_actions;
mod text_completion;
pub mod text_field;
pub mod unwrapping;
mod web_links;

pub use annotation::{
    AnnotatedLine, AnnotationColumn, AnnotationProvider, GAP_BETWEEN_ANNOTATIONS, GutterAnnotation, annotation_anchors, annotation_palette,
};
pub use editor::annotations::annotated_editors;
pub use editor::code_lens::{CodeLens, CodeLensProvider};
pub use editor::color_sample::{ColorSample, SampleMark};
pub use editor::commands::{confirm_undo, undo_question};
pub use editor::completion::{CompletionDetails, CompletionItem, CompletionList, CompletionProvider, FieldValue, FieldValues, ValuesKind};
pub use editor::console;
pub use editor::context_actions::{ActionProvider, ActionRequest, ChangedText, ContextAction, ShowQuickFixes};
pub use editor::decorations::Decorations;
pub use editor::diagnostics::{Diagnostic, FileProblem, Severity, Tag};
pub use editor::excerpt::{Excerpt, SnippetLook};
pub use editor::folding::{ACTIONS as FOLDING_ACTIONS, FoldingKind, FoldingProvider, FoldingRange};
pub use editor::font_sample::EditorFont;
pub use editor::font_size::FontSizeToReset;
pub use editor::fragment::{LineNumbers, RangeMarker};
pub use editor::gutter_icons::{BookmarkClick, GutterBookmark};
pub use editor::hard_wrap::FieldMargin;
pub use editor::highlighting::code_spans;
pub use editor::hover_popup::{DocumentationProvider, HoverDocumentation};
pub use editor::inlay_hints::{ColorProvider, InlayHint, InlayHintProvider};
pub use editor::inspection_popup::{HighlightLevel, InspectionWidget, LevelHandler};
pub use editor::line_gaps::{LineGap, RowsShown};
pub use editor::links::{LinkProvider, TextLink};
pub use editor::markdown_toolbar::{ACTIONS as MARKDOWN_ACTIONS, KEY_CONTEXT as MARKDOWN_KEY_CONTEXT};
pub use editor::navigation::{NAVIGATION, NavigationProvider, USAGES};
pub use editor::occurrences::{Occurrence, OccurrenceProvider};
pub use editor::offered_commands::{CommandPreview, CommandProvider, CommandRequest, FoundCommand};
pub use editor::parameter_info::ParameterInfoProvider;
pub use editor::path_suggestions::{MAX_RECENT_FILES, PathStart, ProjectFiles, References};
pub use editor::postfix::Expressions;
pub use editor::renaming::{REFACTORINGS, RefactoringProvider, Refactorings, refactoring_in_menu};
pub use editor::selection_toolbar;
pub use editor::semantic::SemanticProvider;
pub use editor::snippet::plain_text;
pub use editor::unchanged_folds::{UnchangedFold, ViewPosition};
pub use editor::view_state::ViewState;
pub use editor::writing::WriteAccess;
pub use editor::{ACTIONS, EditMenuState, Editor, EditorEvent, EditorKind, EditorThumbnail, Inspected, Position};
pub use jolt_text::{Document, Opened, document, search};
pub use range_marker::{DocumentChange, apply_change};
pub use search::SearchOptions;
pub use search_bar::{
    ACTIONS as SEARCH_BAR_ACTIONS, FIELD_KEY_CONTEXT as SEARCH_BAR_FIELD_KEY_CONTEXT, FindHistory, FindSettings,
    KEY_CONTEXT as SEARCH_BAR_KEY_CONTEXT,
};
pub use settings::{
    CaretEasing, ChangeMarks, CodeEditingSettings, CodeFoldingSettings, CompletionSettings, EditorSettings, GeneralSettings, JsonSettings,
    ListNumbers, MarkdownSettings, OnSaveSettings, ScrollSettings, SmartBackspace, SmartKeysSettings, StripSpaces, TagSettings, TagTree,
    ViewMode, word_settings,
};
pub use text_field::{EditorTextField, Outline};
pub use web_links::{FileAddress, file_addresses_in, links_in, with_links};
