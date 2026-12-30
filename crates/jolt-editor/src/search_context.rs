// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java (getPresentableName).

//! The places in a text that a search can be limited to, as the user chooses them.

use jolt_text::search::SearchContext;
use jolt_ui::list_popup::{ListEntry, ListItem};

/// `FindInProjectUtil.getPresentableName`; the find bar's `search.context.title` texts are the same.
pub fn name(context: SearchContext, cx: &gpui::App) -> gpui::SharedString {
    let key = match context {
        SearchContext::Any => "find.context.anywhere.scope.label",
        SearchContext::InComments => "find.context.in.comments.scope.label",
        SearchContext::InStringLiterals => "find.context.in.literals.scope.label",
        SearchContext::ExceptComments => "find.context.except.comments.scope.label",
        SearchContext::ExceptStringLiterals => "find.context.except.literals.scope.label",
        SearchContext::ExceptCommentsAndStringLiterals => "find.context.except.comments.and.literals.scope.label",
    };
    jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, &[], cx).unwrap_or_default()
}

/// The id of the find bar's action for it (`ShowFilterPopupGroup`).
fn action(context: SearchContext) -> &'static str {
    match context {
        SearchContext::Any => "SearchContext.Anywhere",
        SearchContext::InComments => "SearchContext.InComments",
        SearchContext::InStringLiterals => "SearchContext.InStringLiterals",
        SearchContext::ExceptComments => "SearchContext.ExceptComments",
        SearchContext::ExceptStringLiterals => "SearchContext.ExceptStringLiterals",
        SearchContext::ExceptCommentsAndStringLiterals => "SearchContext.ExceptCommentsAndStringLiterals",
    }
}

/// A filter popup's toggles, this context's checked.
pub fn entries(chosen: SearchContext, cx: &gpui::App) -> Vec<ListEntry> {
    let entry = |context: SearchContext| {
        let item = ListItem::new(action(context), name(context, cx));
        ListEntry::Item(item.toggle(context == chosen))
    };
    SearchContext::ALL.into_iter().map(entry).collect()
}

/// The context of a chosen entry.
pub fn from_entry(id: &str) -> Option<SearchContext> {
    SearchContext::ALL.into_iter().find(|context| action(*context) == id)
}
