//! A Language Server Protocol client, for any server. It starts a server, keeps the open files'
//! text in sync with it and collects its diagnostics. What only one language needs comes from its
//! plugin (`jolt-plugins`), never from here.
//!
//! It has no gpui dependency and does its reading and writing on threads of its own, so all of
//! [`Client`] can be called from the UI thread.

mod capabilities;
mod checked_text;
mod client;
mod code_actions;
mod code_lens;
mod completion;
mod document_colors;
mod document_links;
mod document_symbols;
mod documentation;
mod documents;
mod file_operations;
mod folding_ranges;
mod hierarchy;
mod inlay_hints;
mod json;
mod navigation;
mod passed_messages;
mod position;
mod process;
mod pulled_diagnostics;
mod refactoring;
mod semantic_tokens;
mod server;
mod signature_help;
mod supposition;
mod transport;
mod uri;
mod watched_files;
mod workspace_edit;
mod workspace_symbols;

pub use client::{Client, ClientConfig, Event, Failure, Handler, Hover, Progress, Response, Sender, ServerRequest, ShownDocument, State};
pub use code_actions::{Action, ActionsOfKind, SourceAction};
pub use code_lens::{CodeLens, LensAction};
pub use completion::{Suggestion, SuggestionDetails, Suggestions};
pub use document_colors::DocumentColor;
pub use document_links::{DocumentLink, LinkTarget};
pub use document_symbols::FileSymbol;
pub use documentation::{Documentation, DocumentationLayout};
pub use documents::Highlighting;
pub use folding_ranges::{FoldingKind, FoldingRange};
pub use hierarchy::{HierarchyItem, Relation};
pub use inlay_hints::InlayHint;
pub use lsp_types as types;
pub use lsp_types::FileChangeType;
pub use navigation::{Destination, Links, Reference, Target, resolve, word_at};
pub use position::{to_offset, to_position, to_range};
pub use process::ServerCommand;
pub use pulled_diagnostics::Pulled;
pub use refactoring::message;
pub use server::{Listener, Output, RunningServer, ServerConfig, WeakServer};
pub use signature_help::{Signature, Signatures};
pub use supposition::Supposition;
pub use uri::{path_to_uri, uri_to_path};
pub use watched_files::FileEvent;
pub use workspace_edit::{FileChange, FileEdit, ServerEdit, edited, file_changes, placed_edits};
pub use workspace_symbols::Symbol;
