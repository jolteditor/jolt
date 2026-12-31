// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/BookmarksManagerImpl.kt (toggle, add, setType and their questions)
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/extensions.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/AddAnotherBookmarkAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/BookmarkOpenTabsAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ChooseBookmarkTypeAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/DeleteBookmarkTypeAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/EditBookmarkAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ToggleBookmarkAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ToggleBookmarkTypeAction.kt

//! The actions on the bookmark of a line, a file or a folder, with the questions they ask.

use gpui::{AnyWindowHandle, App, Entity, Window};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::input_dialog::InputDialogOptions;
use jolt_ui::popup_menu::MenuItem;
use jolt_util::machine_path::MachinePathBuf;

use super::group_dialogs::{self, Asked};
use super::manager::{BUNDLE, BookmarksManager};
use super::model::{Bookmark, BookmarkType, GroupId};
use super::type_chooser::{ChooserEvent, TypeChooser};
use crate::file_path_popup::PopupPlace;
use crate::main_menu::message;

type Manager = Entity<BookmarksManager>;

/// What an action is on (`contextBookmark` and `contextBookmarks`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BookmarkContext {
    One(Bookmark),
    /// Several files that are selected in the Project view.
    Files(Vec<MachinePathBuf>),
}

/// What the actions show for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BookmarkState {
    /// None without a context.
    pub context: Option<BookmarkContext>,
    pub kind: Option<BookmarkType>,
}

impl BookmarkState {
    pub fn new(context: Option<BookmarkContext>, manager: &BookmarksManager) -> Self {
        let kind = match &context {
            Some(BookmarkContext::One(bookmark)) => manager.bookmarks().kind(bookmark),
            _ => None,
        };
        Self { context, kind }
    }

    /// How an action on a bookmark shows: its text, if it is another than its own, and whether it can run; none hides it.
    /// `in_popup` is whether that is a context menu.
    pub fn present(&self, id: &str, in_popup: bool, cx: &App) -> Option<(Option<String>, bool)> {
        let text = |key: &str| Some(message(BUNDLE, key, &[], cx));
        let shown = |shown: bool| shown.then_some((None, true));
        let bookmark = match &self.context {
            None => return None,
            // `checkMultipleSelectionAndDisableAction`.
            Some(BookmarkContext::Files(_)) => return (id == "ToggleBookmark").then(|| (text("bookmark.add.multiple.action.text"), true)),
            Some(BookmarkContext::One(bookmark)) => bookmark,
        };
        match (id, self.kind) {
            ("ToggleBookmark", _) if !in_popup => shown(true),
            ("ToggleBookmark", Some(_)) => Some((text("bookmark.delete.action.text"), true)),
            ("ToggleBookmark", None) => Some((text("bookmark.add.action.text"), true)),
            ("ToggleBookmarkWithMnemonic", None) => Some((text("mnemonic.chooser.bookmark.create.action.text"), true)),
            ("ToggleBookmarkWithMnemonic", Some(BookmarkType::DEFAULT)) => {
                Some((text("mnemonic.chooser.mnemonic.assign.action.text"), true))
            }
            ("ToggleBookmarkWithMnemonic", Some(_)) => {
                Some((Some(message("messages.ActionsBundle", "action.BookmarksView.ChooseType.text", &[], cx)), true))
            }
            ("AddAnotherBookmark", kind) => shown(kind.is_some() && !bookmark.is_line()),
            ("EditBookmark", kind) => shown(kind.is_some()),
            ("DeleteMnemonicFromBookmark", kind) => shown(kind.is_some_and(|kind| kind != BookmarkType::DEFAULT)),
            (id, _) => shown(sign_of(id, "ToggleBookmark").is_some()),
        }
    }

    /// Presents an entry of a context menu; false hides it.
    pub fn present_item(&self, item: &mut MenuItem, cx: &App) -> bool {
        let Some((text, enabled)) = self.present(&item.id, true, cx) else { return false };
        if let Some(text) = text {
            item.text = text.into();
        }
        item.set_enabled(enabled);
        true
    }
}

/// The sign that an action such as `GotoBookmarkA` is for.
pub(crate) fn sign_of(id: &str, action: &str) -> Option<BookmarkType> {
    let mut sign = id.strip_prefix(action)?.chars();
    let kind = BookmarkType::get(sign.next()?);
    (sign.next().is_none() && kind != BookmarkType::DEFAULT).then_some(kind)
}

/// The actions on the bookmark of the context.
const ON_BOOKMARK: [&str; 5] =
    ["ToggleBookmark", "ToggleBookmarkWithMnemonic", "AddAnotherBookmark", "EditBookmark", "DeleteMnemonicFromBookmark"];

/// Whether [`perform`] knows the action.
pub(crate) fn is_action(id: &str) -> bool {
    ON_BOOKMARK.contains(&id) || sign_of(id, "ToggleBookmark").is_some()
}

type Then = Box<dyn FnOnce(&mut App)>;

fn in_window(window: AnyWindowHandle, cx: &mut App, run: impl FnOnce(&mut Window, &mut App)) {
    window.update(cx, |_, window, cx| run(window, cx)).ok();
}

/// `canRewriteType`: runs `then` once it is fine that another bookmark loses the sign, which it may ask.
fn rewriting(manager: &Manager, kind: BookmarkType, allowed: &Bookmark, window: &mut Window, cx: &mut App, then: Then) {
    let model = manager.read(cx).bookmarks();
    let taken = model.sign_taken_by(kind, allowed).filter(|_| !model.view.rewrite_bookmark_type);
    let (Some(taken), Some(sign)) = (taken, kind.mnemonic()) else { return then(cx) };
    let sign = sign.to_string();
    let name = taken.path().file_name().unwrap_or(taken.path().as_os_str()).to_string_lossy();
    let text = match taken {
        Bookmark::Line(line) => {
            message(BUNDLE, "bookmark.type.confirmation.line.bookmark", &[&sign, &name, &(line.line + 1).to_string()], cx)
        }
        Bookmark::File(_) => message(BUNDLE, "bookmark.type.confirmation.file.bookmark", &[&sign, &name], cx),
        Bookmark::Invalid(_) => message(BUNDLE, "bookmark.type.confirmation.bookmark", &[&sign], cx),
    };
    let options = AlertOptions {
        title: message(BUNDLE, "bookmark.type.confirmation.title", &[], cx).into(),
        message: text.into(),
        options: vec![message(BUNDLE, "bookmark.type.confirmation.button", &[], cx).into(), "Cancel".into()],
        default: 0,
        icon: AlertIcon::Warning,
        // `DoNotAskOption.Adapter`, IdeCoreBundle `dialog.options.do.not.ask`.
        do_not_ask: Some("Don't ask again".into()),
        help: None,
    };
    let manager = manager.clone();
    let answered = move |choice, checked, cx: &mut App| {
        if choice == Some(0) {
            manager.update(cx, |manager, cx| manager.change_view(cx, |view| view.rewrite_bookmark_type = checked));
            then(cx);
        }
    };
    AlertDialog::show_checked(options, window, answered, cx);
}

fn set_kind(manager: &Manager, bookmark: &Bookmark, kind: BookmarkType, window: &mut Window, cx: &mut App, then: Then) {
    let (set, bookmark_of) = (manager.clone(), bookmark.clone());
    let set = move |cx: &mut App| {
        set.update(cx, |manager, cx| manager.change(cx, |model| model.set_kind(&bookmark_of, kind)));
        then(cx);
    };
    rewriting(manager, kind, bookmark, window, cx, Box::new(set));
}

/// `add`: to the list there is, or the one that is asked for.
fn add(manager: &Manager, bookmark: &Bookmark, kind: BookmarkType, window: &mut Window, cx: &mut App, then: Then) {
    let groups = manager.update(cx, |manager, cx| manager.change(cx, |model| model.groups_to_add(bookmark)));
    let (add_to, bookmark, handle) = (manager.clone(), bookmark.clone(), window.window_handle());
    let add = move |group: GroupId, cx: &mut App| {
        in_window(handle, cx, |window, cx| {
            let (manager, added) = (add_to.clone(), bookmark.clone());
            let add = move |cx: &mut App| {
                manager.update(cx, |manager, cx| manager.change(cx, |model| model.add(group, added, kind, None)));
                then(cx);
            };
            rewriting(&add_to, kind, &bookmark, window, cx, Box::new(add));
        })
    };
    match groups.as_deref() {
        None => {}
        // The window is in use here.
        Some(&[group]) => cx.defer(move |cx| add(group, cx)),
        Some([]) => group_dialogs::show(manager, Asked::Create, true, window, cx, add),
        Some(groups) => group_dialogs::show(manager, Asked::Select(groups.to_vec()), true, window, cx, add),
    }
}

/// `BookmarksManager.toggle`.
fn toggle_kind(manager: &Manager, bookmark: &Bookmark, kind: BookmarkType, window: &mut Window, cx: &mut App, then: Then) {
    match manager.read(cx).bookmarks().kind(bookmark) {
        None => add(manager, bookmark, kind, window, cx, then),
        Some(old) if old == kind => {
            manager.update(cx, |manager, cx| manager.change(cx, |model| model.remove(bookmark)));
            then(cx);
        }
        Some(_) => set_kind(manager, bookmark, kind, window, cx, then),
    }
}

fn set_description(manager: &Manager, bookmark: &Bookmark, text: &str, all: bool, cx: &mut App) {
    manager.update(cx, |manager, cx| {
        let groups = manager.bookmarks().groups_of(bookmark);
        manager.change(cx, |model| {
            for group in groups.into_iter().take(if all { usize::MAX } else { 1 }) {
                model.set_description(group, bookmark, text);
            }
        })
    });
}

/// `ToggleBookmarkAction`: a line's bookmark is described by the `selected` text, if any.
fn toggle(manager: &Manager, context: BookmarkContext, selected: Option<String>, window: &mut Window, cx: &mut App) {
    match context {
        BookmarkContext::One(bookmark) => {
            let kind = manager.read(cx).bookmarks().kind(&bookmark).unwrap_or_default();
            let (describe, described) = (manager.clone(), bookmark.clone());
            let then = move |cx: &mut App| {
                if let Some(text) = selected.filter(|text| !text.trim().is_empty()) {
                    set_description(&describe, &described, &text, true, cx);
                }
            };
            toggle_kind(manager, &bookmark, kind, window, cx, Box::new(then));
        }
        BookmarkContext::Files(files) => {
            let groups = manager.read(cx).bookmarks().groups().iter().map(|group| group.id).collect();
            let add_to = manager.clone();
            group_dialogs::show(manager, Asked::Select(groups), false, window, cx, move |group, cx| add_files(&add_to, group, files, cx));
        }
    }
}

fn add_files(manager: &Manager, group: GroupId, files: Vec<MachinePathBuf>, cx: &mut App) {
    manager.update(cx, |manager, cx| {
        manager.change(cx, |model| {
            for file in files {
                model.add(group, Bookmark::File(file), BookmarkType::DEFAULT, None);
            }
        })
    });
}

/// `BookmarkOpenTabsAction`: a new list with the open `files`.
pub(crate) fn bookmark_open_tabs(manager: &Manager, files: Vec<MachinePathBuf>, window: &mut Window, cx: &mut App) {
    let add_to = manager.clone();
    group_dialogs::show(manager, Asked::Create, false, window, cx, move |group, cx| add_files(&add_to, group, files, cx));
}

/// `ChooseBookmarkTypeAction`.
pub(super) fn choose_sign(manager: &Manager, bookmark: Bookmark, place: PopupPlace, window: &mut Window, cx: &mut App) {
    let model = manager.read(cx).bookmarks();
    let kind = model.kind(&bookmark);
    let description = model.first_description(&bookmark).unwrap_or_default();
    let assigned = model.assigned_signs();
    let title = match kind {
        None => "mnemonic.chooser.bookmark.create.popup.title",
        Some(BookmarkType::DEFAULT) => "mnemonic.chooser.mnemonic.assign.popup.title",
        Some(_) => "mnemonic.chooser.mnemonic.change.popup.title",
    };
    let title = message(BUNDLE, title, &[], cx);
    let chooser = TypeChooser::open(title, kind, assigned, &description, place, window, cx);
    let (manager, handle) = (manager.clone(), window.window_handle());
    let chosen = move |_: Entity<TypeChooser>, event: &ChooserEvent, cx: &mut App| {
        let ChooserEvent::Chosen(kind, description) = event else { return };
        let (kind, description) = (*kind, description.clone());
        let (describe, described) = (manager.clone(), bookmark.clone());
        let then: Then = Box::new(move |cx| {
            if !description.is_empty() {
                set_description(&describe, &described, &description, false, cx);
            }
        });
        in_window(handle, cx, |window, cx| match manager.read(cx).bookmarks().kind(&bookmark) {
            None => add(&manager, &bookmark, kind, window, cx, then),
            Some(old) if old == kind => then(cx),
            Some(_) => set_kind(&manager, &bookmark, kind, window, cx, then),
        });
    };
    cx.subscribe(&chooser, chosen).detach();
}

/// `EditBookmarkAction`.
fn edit(manager: &Manager, bookmark: Bookmark, window: &mut Window, cx: &mut App) {
    let group = manager.read(cx).bookmarks().groups_of(&bookmark).first().copied();
    if let Some(group) = group {
        describe(manager, group, bookmark, window, cx);
    }
}

/// `BookmarkListProvider.performEdit`: asks for the description that a bookmark has in a list. One that isn't in it, a file
/// shown to hold its lines, is added.
pub(super) fn describe(manager: &Manager, group: GroupId, bookmark: Bookmark, window: &mut Window, cx: &mut App) {
    let description = manager.read(cx).bookmarks().description(group, &bookmark);
    let title = message(BUNDLE, "action.bookmark.edit.description.dialog.title", &[], cx);
    let text = message(BUNDLE, "action.bookmark.edit.description.dialog.message", &[], cx);
    let manager = manager.clone();
    let is_known = description.is_some();
    let named = move |text: String, cx: &mut App| {
        manager.update(cx, |manager, cx| {
            manager.change(cx, |model| match is_known {
                true => model.set_description(group, &bookmark, &text),
                false => _ = model.add(group, bookmark.clone(), BookmarkType::DEFAULT, Some(text)),
            })
        })
    };
    InputDialogOptions::new(title, text).initial(&description.unwrap_or_default()).show(window, named, cx);
}

/// Runs an action on bookmarks; false for another. `selected` is the text selected in the editor it runs in, and `place`
/// where a popup of it goes.
pub(crate) fn perform(
    id: &str,
    manager: &Manager,
    context: Option<BookmarkContext>,
    selected: Option<String>,
    place: PopupPlace,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if !is_action(id) {
        return false;
    }
    let state = BookmarkState::new(context, manager.read(cx));
    if state.present(id, false, cx).is_none() {
        return true;
    }
    match (id, state.context) {
        ("ToggleBookmark", Some(context)) => toggle(manager, context, selected, window, cx),
        (id, Some(BookmarkContext::One(bookmark))) => match id {
            "ToggleBookmarkWithMnemonic" => choose_sign(manager, bookmark, place, window, cx),
            "AddAnotherBookmark" => add(manager, &bookmark, state.kind.unwrap_or_default(), window, cx, Box::new(|_| {})),
            "EditBookmark" => edit(manager, bookmark, window, cx),
            "DeleteMnemonicFromBookmark" => set_kind(manager, &bookmark, BookmarkType::DEFAULT, window, cx, Box::new(|_| {})),
            _ => toggle_kind(manager, &bookmark, sign_of(id, "ToggleBookmark").unwrap_or_default(), window, cx, Box::new(|_| {})),
        },
        _ => {}
    }
    true
}
