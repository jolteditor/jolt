//! Bookmarks (`com.intellij.ide.bookmark`): lines, files and folders marked in lists, each perhaps with a digit or letter.

mod actions;
mod dragging;
mod following;
mod group_dialogs;
mod manager;
mod model;
mod popups;
mod tree;
mod type_chooser;
mod view;
mod view_actions;

pub(crate) use actions::{BookmarkContext, BookmarkState, bookmark_open_tabs, is_action, perform, sign_of};
pub(crate) use manager::{BookmarksEvent, BookmarksManager};
pub use model::*;
pub(crate) use popups::{BookmarksPopupEvent, LineBookmarks, show_line_bookmarks, show_sign_bookmarks};
pub(crate) use view::{BookmarksView, BookmarksViewEvent};
