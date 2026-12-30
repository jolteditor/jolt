// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/GroupCreateAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NodeChooseTypeAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NodeDeleteAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NodeDeleteTypeAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NodeEditAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NodeMoveAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/OpenBookmarkedFilesAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/SortGroupBookmarksAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ToggleDefaultGroupAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/BookmarkListProvider.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/GroupListProvider.kt

//! The actions of the Bookmarks tool window: its header's, its options and those on the selected rows.

use std::collections::HashSet;

use gpui::{App, Context, Window};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::tree::TreeNode;

use super::actions::{choose_sign, describe};
use super::group_dialogs::{self, Asked};
use super::manager::BUNDLE;
use super::model::{Bookmark, BookmarkType, GroupId};
use super::tree::NodeId;
use super::view::{BookmarksView, BookmarksViewEvent};
use crate::file_path_popup::PopupPlace;
use crate::main_menu::message;

/// The rows beside each other that `id` is among.
fn siblings<'a>(nodes: &'a [TreeNode<NodeId>], id: &NodeId) -> Option<&'a [TreeNode<NodeId>]> {
    if nodes.iter().any(|node| node.id == *id) {
        return Some(nodes);
    }
    nodes.iter().find_map(|node| siblings(&node.children, id))
}

impl BookmarksView {
    /// A row's children, if the tree has the row.
    fn children(&self, id: &NodeId, cx: &App) -> Vec<TreeNode<NodeId>> {
        let node = siblings(self.tree.read(cx).roots(), id).and_then(|nodes| nodes.iter().find(|node| node.id == *id));
        node.map(|node| node.children.clone()).unwrap_or_default()
    }

    /// `NodeMoveAction.process`: the selected row and the one it would change places with.
    fn move_target(&self, down: bool, cx: &App) -> Option<(NodeId, NodeId)> {
        let id = self.selected(cx)?;
        let nodes = siblings(self.tree.read(cx).roots(), &id)?;
        let index = nodes.iter().position(|node| node.id == id)?;
        let other = nodes.get(if down { index + 1 } else { index.checked_sub(1)? })?.id.clone();
        let can = match (&id, &other) {
            (NodeId::Group(one), NodeId::Group(other)) => {
                let default = self.manager().read(cx).bookmarks().default_group();
                default != Some(*one) && default != Some(*other)
            }
            (NodeId::Bookmark(..), NodeId::Bookmark(..)) => true,
            _ => false,
        };
        can.then_some((id, other))
    }

    /// The one selected bookmark that is known, with its sign: a file that only holds its lines isn't.
    fn selected_kind(&self, cx: &App) -> Option<(Bookmark, BookmarkType)> {
        let bookmark = self.selected(cx)?.bookmark()?.clone();
        let kind = self.manager().read(cx).bookmarks().kind(&bookmark)?;
        Some((bookmark, kind))
    }

    /// Whether the rows can be deleted: only bookmarks, or only lists.
    fn can_delete(nodes: &[NodeId]) -> bool {
        let is_list = |id: &NodeId| matches!(id, NodeId::Group(_));
        !nodes.is_empty() && (nodes.iter().all(is_list) || nodes.iter().all(|id| id.bookmark().is_some()))
    }

    /// The lists that the selected rows are in, each once.
    fn selected_groups(&self, cx: &App) -> Vec<GroupId> {
        let mut groups: Vec<GroupId> = Vec::new();
        for group in self.selection(cx).iter().map(NodeId::group) {
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        groups
    }

    /// Whether all that is selected is in bookmarked folders, whose files have the Project view's menu.
    pub(crate) fn is_in_folder(&self, cx: &App) -> bool {
        let selection = self.selection(cx);
        !selection.is_empty() && selection.iter().all(|id| matches!(id, NodeId::Child { .. }))
    }

    /// Whether a list is the only selected row.
    pub(crate) fn is_list_selected(&self, cx: &App) -> bool {
        matches!(self.selected(cx), Some(NodeId::Group(_)))
    }

    /// Whether an action can run now (`update`'s `isEnabled`).
    pub(crate) fn can(&self, id: &str, cx: &App) -> bool {
        let selection = self.selection(cx);
        let model = self.manager().read(cx).bookmarks();
        match id {
            "BookmarksView.Rename" => matches!(self.selected(cx), Some(NodeId::Group(_) | NodeId::Bookmark(..))),
            "BookmarksView.DefaultGroup" => self.is_list_selected(cx),
            "BookmarksView.Delete" => Self::can_delete(&selection),
            "BookmarksView.DeleteType" => {
                let has_sign =
                    |id: &NodeId| id.bookmark().and_then(|one| model.kind(one)).is_some_and(|kind| kind != BookmarkType::DEFAULT);
                !selection.is_empty() && selection.iter().all(has_sign)
            }
            "BookmarksView.ChooseType" => self.selected_kind(cx).is_some(),
            "BookmarksView.MoveUp" => self.move_target(false, cx).is_some(),
            "BookmarksView.MoveDown" => self.move_target(true, cx).is_some(),
            "BookmarksView.SortGroupBookmarks" => !selection.is_empty(),
            "OpenBookmarkGroup" => !selection.is_empty() && selection.iter().all(|id| matches!(id, NodeId::Group(_))),
            // `canNavigateToSource`.
            "BookmarksView.ShowPreview" => {
                !self.is_vertical()
                    && match self.selected(cx) {
                        Some(NodeId::Child { is_dir, .. }) => !is_dir,
                        Some(NodeId::Bookmark(_, Bookmark::File(path))) => !self.rows.is_folder(&path, cx),
                        Some(NodeId::Bookmark(_, Bookmark::Line(_))) => true,
                        _ => false,
                    }
            }
            "SelectInProjectView" => !self.selected_files(cx).is_empty(),
            "ExpandAll" | "CollapseAll" => !self.tree.read(cx).rows().is_empty(),
            _ => true,
        }
    }

    /// An entry of the popup menu; false hides it.
    pub(crate) fn present(&self, item: &mut MenuItem, cx: &App) -> bool {
        let id = item.id.clone();
        let enabled = self.can(&id, cx);
        item.set_enabled(enabled);
        let own = |key: &str| message(BUNDLE, key, &[], cx).into();
        match id.as_ref() {
            "BookmarksView.Rename" => {
                match self.selected(cx) {
                    Some(NodeId::Group(_)) => item.text = own("bookmark.group.rename.action.text"),
                    Some(NodeId::Bookmark(..)) => {
                        item.text = message("messages.ActionsBundle", "action.EditBookmark.text", &[], cx).into();
                    }
                    _ => {}
                }
                true
            }
            "BookmarksView.DefaultGroup" => {
                let default = self.manager().read(cx).bookmarks().default_group();
                if self.selected(cx).is_some_and(|id| Some(id.group()) == default) {
                    item.text = own("default.bookmark.group.unmark.action.text");
                }
                enabled
            }
            "BookmarksView.Delete" => {
                let of_lists = self.selection(cx).iter().all(|id| matches!(id, NodeId::Group(_)));
                item.text = own(if of_lists { "bookmark.group.delete.action.text" } else { "bookmark.delete.action.text" });
                enabled
            }
            "BookmarksView.ChooseType" => {
                if self.selected_kind(cx).is_some_and(|(_, kind)| kind == BookmarkType::DEFAULT) {
                    item.text = own("mnemonic.chooser.mnemonic.assign.action.text");
                }
                enabled
            }
            "BookmarksView.MoveUp" => enabled || self.can("BookmarksView.MoveDown", cx),
            "BookmarksView.MoveDown" => enabled || self.can("BookmarksView.MoveUp", cx),
            _ => enabled,
        }
    }

    /// The tool window's own options (`Bookmarks.ToolWindow.GearActions`), in the menu of the header's button or of its empty space.
    pub(crate) fn gear_entries(&self, from_button: bool, place: &'static str, cx: &App) -> Vec<MenuEntry> {
        let view = &self.manager().read(cx).bookmarks().view;
        let preview = cx.try_global::<jolt_settings::PreviewTabs>().is_some_and(|tabs| tabs.0);
        let present = |item: &mut MenuItem| {
            let on = match item.id.as_ref() {
                // `ViewToggleAction` finds no view (`BOOKMARKS_VIEW`) in the header, but from its button.
                "BookmarksView.GroupLineBookmarks" | "BookmarksView.OpenInPreviewTab" | "BookmarksView.AutoscrollToSource"
                    if !from_button =>
                {
                    return false;
                }
                "BookmarksView.GroupLineBookmarks" => view.group_line_bookmarks,
                "BookmarksView.RewriteBookmarkType" => !view.rewrite_bookmark_type,
                "BookmarksView.AskBeforeDeletingLists" => view.ask_before_deleting_lists,
                "BookmarksView.OpenInPreviewTab" if self.opens_in_tab(cx) => preview,
                "BookmarksView.AutoscrollToSource" if self.opens_in_tab(cx) => view.autoscroll_to_source,
                // `ToggleOptionAction` hides one that isn't enabled; IntelliJ never enables Always Select Opened Element.
                _ => return false,
            };
            item.icon = if on { MenuIcon::Checked } else { MenuIcon::Unchecked };
            item.set_enabled(true);
            true
        };
        let mut entries = jolt_ui::popup_menu::present(ActionGroups::entries_at("Bookmarks.ToolWindow.GearActions", place, cx), &present);
        entries.push(MenuEntry::Separator);
        entries.push(crate::context_menus::speed_search_entry(!self.tree.read(cx).rows().is_empty(), cx));
        entries
    }

    /// Performs an action of the menus or the keymap; whether it is one of the tool window's.
    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let manager = self.manager().clone();
        // `use-shortcut-of`.
        let id = match id {
            "$Delete" => "BookmarksView.Delete",
            "ToggleBookmarkWithMnemonic" => "BookmarksView.ChooseType",
            "EditSource" if self.can("OpenBookmarkGroup", cx) => "OpenBookmarkGroup",
            // `contextBookmark` is none in this tool window.
            id if super::is_action(id) => return true,
            id => id,
        };
        if !self.can(id, cx) {
            return id.starts_with("BookmarksView.");
        }
        let toggle = |cx: &mut Context<Self>, option: fn(&mut super::ViewState) -> &mut bool| {
            manager.update(cx, |manager, cx| {
                manager.change_view(cx, |view| {
                    let on = option(view);
                    *on = !*on;
                })
            })
        };
        match id {
            "BookmarksView.Create" => group_dialogs::show(&manager, Asked::Create, false, window, cx, |_, _| {}),
            "BookmarksView.Rename" => match self.selected(cx) {
                Some(NodeId::Group(group)) => group_dialogs::show(&manager, Asked::Rename(group), false, window, cx, |_, _| {}),
                Some(NodeId::Bookmark(group, bookmark)) => describe(&manager, group, bookmark, window, cx),
                _ => {}
            },
            "BookmarksView.DefaultGroup" => {
                if let Some(NodeId::Group(group)) = self.selected(cx) {
                    manager.update(cx, |manager, cx| {
                        let is_default = manager.bookmarks().default_group() == Some(group);
                        manager.change(cx, |model| model.set_default(group, !is_default))
                    });
                }
            }
            "BookmarksView.Delete" => self.delete(window, cx),
            "BookmarksView.DeleteType" => {
                let bookmarks: Vec<_> = self.selection(cx).iter().filter_map(|id| id.bookmark().cloned()).collect();
                manager.update(cx, |manager, cx| {
                    manager.change(cx, |model| {
                        for bookmark in &bookmarks {
                            model.set_kind(bookmark, BookmarkType::DEFAULT);
                        }
                    })
                });
            }
            "BookmarksView.ChooseType" => {
                let (place, chosen) = (self.popup_location(cx), self.selected_kind(cx));
                if let (Some(place), Some((bookmark, _))) = (place, chosen) {
                    choose_sign(&manager, bookmark, PopupPlace::at(place), window, cx);
                }
            }
            "BookmarksView.MoveUp" | "BookmarksView.MoveDown" => {
                let Some(moved) = self.move_target(id == "BookmarksView.MoveDown", cx) else { return true };
                manager.update(cx, |manager, cx| {
                    manager.change(cx, |model| match moved {
                        (NodeId::Group(group), NodeId::Group(other)) => model.move_group(group, other),
                        (NodeId::Bookmark(group, bookmark), NodeId::Bookmark(_, other)) => model.move_bookmark(group, &bookmark, &other),
                        _ => {}
                    })
                });
            }
            "BookmarksView.SortGroupBookmarks" => {
                let groups = self.selected_groups(cx);
                let paths: HashSet<_> = manager.read(cx).bookmarks().bookmarks().map(|bookmark| bookmark.path().to_owned()).collect();
                let folders = paths.into_iter().filter(|path| crate::files::is_folder(path, cx)).collect();
                let sort = |model: &mut super::model::Bookmarks| groups.into_iter().for_each(|group| model.sort(group, &folders));
                manager.update(cx, |manager, cx| manager.change(cx, sort));
            }
            "OpenBookmarkGroup" => {
                let nodes = self.selection(cx).iter().flat_map(|id| self.children(id, cx)).collect::<Vec<_>>();
                for bookmark in nodes.iter().filter_map(|node| node.id.bookmark()) {
                    cx.emit(BookmarksViewEvent::Go(bookmark.clone()));
                }
            }
            "BookmarksView.GroupLineBookmarks" => toggle(cx, |view| &mut view.group_line_bookmarks),
            "BookmarksView.RewriteBookmarkType" => toggle(cx, |view| &mut view.rewrite_bookmark_type),
            "BookmarksView.AskBeforeDeletingLists" => toggle(cx, |view| &mut view.ask_before_deleting_lists),
            "BookmarksView.ShowPreview" => {
                toggle(cx, |view| &mut view.show_preview);
                self.option_changed(cx);
            }
            "BookmarksView.AutoscrollToSource" => {
                toggle(cx, |view| &mut view.autoscroll_to_source);
                self.option_changed(cx);
            }
            "BookmarksView.OpenInPreviewTab" => {
                let on = cx.try_global::<jolt_settings::PreviewTabs>().is_some_and(|tabs| tabs.0);
                cx.set_global(jolt_settings::PreviewTabs(!on));
                jolt_settings::save(cx);
                self.option_changed(cx);
            }
            "SelectInProjectView" => {
                if let Some(file) = self.selected_files(cx).into_iter().next() {
                    cx.emit(BookmarksViewEvent::SelectInProject(file));
                }
            }
            "EditSource" => match self.selected(cx) {
                Some(id) => self.edit_source(&id, cx),
                None => return false,
            },
            "ExpandAll" => self.expand_all(cx),
            "CollapseAll" => self.tree.update(cx, |tree, cx| tree.collapse_all_to_top(cx)),
            "SpeedSearch" | "Find" => self.tree.update(cx, |tree, cx| tree.start_search("", window, cx)),
            "NextOccurence" | "PreviousOccurence" => self.go_to_occurrence(id == "NextOccurence", cx),
            _ => return false,
        }
        true
    }

    /// `askBeforeDeleting`.
    fn asks_before_deleting(&self, nodes: &[NodeId], cx: &App) -> bool {
        if !self.manager().read(cx).bookmarks().view.ask_before_deleting_lists {
            return false;
        }
        let first = match nodes {
            [] => return false,
            [first] => first,
            _ => return true,
        };
        if matches!(first, NodeId::Bookmark(_, Bookmark::File(path)) if self.rows.is_folder(path, cx)) {
            return false;
        }
        match self.children(first, cx).as_slice() {
            [] => false,
            [only] => only.children.len() > 1,
            _ => true,
        }
    }

    /// `deleteSelectedNodes`, with its question.
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nodes = self.selection(cx);
        // A file takes the lines it shows with it.
        let mut deleted = Vec::new();
        for id in &nodes {
            if matches!(id, NodeId::Bookmark(_, Bookmark::File(_))) {
                deleted.extend(self.children(id, cx).into_iter().map(|node| node.id).filter(|id| id.bookmark().is_some()));
            }
            deleted.push(id.clone());
        }
        let manager = self.manager().clone();
        let delete = move |manager: &gpui::Entity<super::BookmarksManager>, cx: &mut App| {
            manager.update(cx, |manager, cx| {
                manager.change(cx, |model| {
                    for id in &deleted {
                        match id {
                            NodeId::Group(group) => model.remove_group(*group),
                            NodeId::Bookmark(group, bookmark) => model.remove_from(*group, bookmark),
                            NodeId::Child { .. } => {}
                        }
                    }
                })
            })
        };
        if !self.asks_before_deleting(&nodes, cx) {
            return delete(&manager, cx);
        }
        let text = |key: &str, args: &[&str]| message(BUNDLE, &format!("dialog.message.delete.{key}"), args, cx);
        let (title, question) = match nodes.as_slice() {
            [NodeId::Bookmark(_, Bookmark::File(path))] => {
                let count = self.children(&nodes[0], cx).len().to_string();
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                (text("single.node.title", &[]), text("single.node", &[&count, &name]))
            }
            [NodeId::Group(group)] => {
                let name = self.manager().read(cx).bookmarks().group(*group).map(|group| group.name.clone()).unwrap_or_default();
                (text("single.list.title", &[]), text("single.list", &[&name]))
            }
            nodes if nodes.iter().all(|id| matches!(id, NodeId::Group(_))) => {
                (text("multiple.lists.title", &[]), text("multiple.lists", &[]))
            }
            _ => (text("multiple.nodes.title", &[]), text("multiple.nodes", &[])),
        };
        let options = AlertOptions {
            title: title.into(),
            message: question.into(),
            options: vec![text("button", &[]).into(), message(BUNDLE, "dialog.message.cancel.button", &[], cx).into()],
            default: 0,
            icon: AlertIcon::Warning,
            // `DoNotAskOption.Adapter`, IdeCoreBundle `dialog.options.do.not.ask`.
            do_not_ask: Some("Don't ask again".into()),
            help: None,
        };
        let answered = move |choice: Option<usize>, checked: bool, cx: &mut App| {
            if choice == Some(0) {
                manager.update(cx, |manager, cx| manager.change_view(cx, |view| view.ask_before_deleting_lists = !checked));
                delete(&manager, cx);
            }
        };
        AlertDialog::show_checked(options, window, answered, cx);
    }
}
