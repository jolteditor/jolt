//! Bookmarks (`com.intellij.ide.bookmark`): lines, files and folders marked in lists, each perhaps with a digit or letter.

mod actions;
mod following;
mod group_dialogs;
#[expect(dead_code, reason = "the Bookmarks tool window will read them")]
mod manager;
#[expect(dead_code, reason = "the Bookmarks tool window will use the rest")]
mod model;
mod type_chooser;

pub(crate) use actions::{BookmarkContext, BookmarkState, bookmark_open_tabs, is_action, perform, sign_of};
pub(crate) use manager::BookmarksManager;
pub use model::*;
