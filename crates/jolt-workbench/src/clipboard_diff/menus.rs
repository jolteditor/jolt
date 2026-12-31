// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java (createEditorPopupActions, createAdditionalEditorGutterActions)
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleOnesideDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/OnesideTextDiffViewer.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffViewerUtil.java
// - platform/diff-impl/src/com/intellij/diff/actions/impl/SetEditorSettingsActionGroup.kt
// - platform/diff-impl/src/com/intellij/diff/actions/CompareClipboardWithSelectionAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateDiffViewerAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/lst/LocalTrackerDiffUtil.kt (createTrackerEditorPopupActions)

//! The context menus of a comparison's sides and of the gutters beside them.

use gpui::{App, Context, Entity, Pixels, Point, SharedString, Subscription, WeakEntity, Window};
use jolt_editor::{Editor, EditorEvent};
use jolt_settings::{BreadcrumbsPlacement, TextDiffSettings};
use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem, present};

use super::{ClipboardDiff, CompareWithClipboard, SideText};
use crate::change_diff::Revision;
use crate::context_menus::FileInfo;
use crate::diff_viewer::{ChangeList, Copying, DiffSide, DiffTitle, INCLUDE, SimpleDiffViewer};

pub(super) const DIFF_BUNDLE: &str = "messages.DiffBundle";
pub(super) const ACTIONS_BUNDLE: &str = "messages.ActionsBundle";
/// `TextDiffViewerUtil.ToggleAutoScrollAction` and `ToggleExpandByDefaultAction`, which have no ids there.
pub(super) const SYNCHRONIZE_SCROLLING: &str = "Diff.SynchronizeScrolling";
pub(super) const COLLAPSE_UNCHANGED: &str = "Diff.CollapseUnchangedFragments";
pub(super) const ALIGN_CHANGES: &str = "Vcs.Diff.ToggleDiffAligningMode";

/// Which of a side's menus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Text,
    Gutter,
}

pub(super) fn message(bundle: &str, key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message(bundle, key, args, cx).unwrap_or_default()
}

pub(super) fn toggle(id: impl Into<SharedString>, text: SharedString, checked: bool) -> MenuItem {
    MenuItem { icon: if checked { MenuIcon::Checked } else { MenuIcon::Unchecked }, ..MenuItem::new(id, text) }
}

impl ClipboardDiff {
    /// Opens the menus of the viewer's sides (`TextDiffViewerUtil.EditorActionsPopup`, `installGutterPopup`).
    pub(super) fn listen_for_menus(viewer: &Entity<SimpleDiffViewer>, cx: &mut Context<Self>) -> [Subscription; 2] {
        let editors = viewer.read(cx).editors().clone();
        [0, 1].map(|side| {
            cx.subscribe(&editors[side], move |_, editor, event, cx| {
                let this: WeakEntity<Self> = cx.weak_entity();
                let (place, position) = match event {
                    EditorEvent::AnnotationPopup { position, line } => {
                        let (position, line) = (*position, *line);
                        cx.defer(move |cx| {
                            cx.with_window(editor.entity_id(), |window, cx| {
                                this.update(cx, |this, cx| {
                                    let in_dialog = this.in_dialog;
                                    crate::annotate::menu::show(
                                        this,
                                        |this| &mut this.menu,
                                        &editor,
                                        line,
                                        in_dialog,
                                        position,
                                        window,
                                        cx,
                                    );
                                })
                                .ok();
                            });
                        });
                        return;
                    }
                    EditorEvent::ContentPopup { position } => (Place::Text, *position),
                    EditorEvent::GutterPopup { position, .. } => (Place::Gutter, *position),
                    _ => return,
                };
                cx.defer(move |cx| {
                    cx.with_window(editor.entity_id(), |window, cx| {
                        this.update(cx, |this, cx| this.show_menu(side, place, position, window, cx)).ok();
                    });
                });
            })
        })
    }

    fn show_menu(&mut self, side: usize, place: Place, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let has_history = self.has_history(side, cx);
        let show = move |this: &mut Self, has_history: bool, window: &mut Window, cx: &mut Context<Self>| {
            this.show_menu_with(side, place, has_history, position, window, cx);
        };
        ContextMenu::fill(self, |this| &mut this.menu, has_history, position, show, window, cx);
    }

    fn show_menu_with(
        &mut self,
        side: usize,
        place: Place,
        has_history: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.menu_entries(side, place, has_history, cx);
        let chosen =
            move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| this.choose(side, &id, window, cx);
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
        let entries = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.menu_entries(side, place, has_history, cx);
        ContextMenu::keep_for_toggles(self, |this| &mut this.menu, entries, window, cx);
    }

    /// `has_history` is whether the side's text can be annotated.
    fn menu_entries(&self, side: usize, place: Place, has_history: bool, cx: &App) -> Vec<MenuEntry> {
        let viewer = self.viewer.read(cx);
        let settings = viewer.shown_settings(cx);
        let own_group = |group: &str| self.group_entries(group, side, has_history, cx);
        match (place, viewer.is_one_sided()) {
            (Place::Text, true) => own_group("Diff.EditorPopupMenu"),
            (Place::Text, false) => {
                let mut entries = viewer.copy_items(side, cx);
                entries.extend(changelist_items(viewer, side, cx));
                entries.push(MenuEntry::Separator);
                entries.extend(own_group("Diff.EditorPopupMenu"));
                entries.push(MenuEntry::Separator);
                entries.extend(settings_items(true, settings, cx));
                entries
            }
            (Place::Gutter, one_sided) => {
                let mut entries = own_group("Diff.EditorGutterPopupMenu");
                entries.extend(settings_items(!one_sided, settings, cx));
                entries.extend(appearance_items(settings, cx));
                entries
            }
        }
    }

    /// What plugins and the VCS add (`IdeActions.GROUP_DIFF_EDITOR_POPUP`, `GROUP_DIFF_EDITOR_GUTTER_POPUP`).
    fn group_entries(&self, group: &str, side: usize, has_history: bool, cx: &App) -> Vec<MenuEntry> {
        present(ActionGroups::entries_at(group, "EditorPopup", cx), &|item| match item.id.as_ref() {
            "CompareClipboardWithSelection" => {
                item.set_enabled(true);
                // Nothing opens it from a dialog.
                item.unported = self.in_dialog;
                true
            }
            "Annotate" => {
                let annotated = self.viewer.read(cx).editors()[side].read(cx).has_annotation();
                item.text = "Annotate with Git Blame".into();
                item.set_enabled(true);
                item.icon = if annotated { MenuIcon::Checked } else { MenuIcon::Unchecked };
                annotated || has_history
            }
            _ => false,
        })
    }

    fn choose(&mut self, side: usize, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "CompareClipboardWithSelection" => {
                let compared = self.side_for_clipboard(side, cx);
                cx.emit(CompareWithClipboard(compared));
            }
            "Annotate" => self.toggle_annotation(side, cx),
            _ if let Some((_, includes)) = INCLUDE.into_iter().find(|(include, _)| *include == id) => {
                self.viewer.update(cx, |viewer, cx| viewer.include_selected(side, includes, cx));
            }
            _ => match Copying::of_action(id) {
                Some(copying) => self.viewer.update(cx, |viewer, cx| viewer.copy_selected_by_menu(side, copying, window, cx)),
                None => self.choose_setting(id, window, cx),
            },
        }
    }

    /// `CompareClipboardWithSelectionAction.createContent`: a side's document or text, or what is selected of it.
    fn side_for_clipboard(&self, side: usize, cx: &App) -> SideText {
        let viewer = self.viewer.read(cx);
        let editor = viewer.editors()[side].read(cx);
        let path = self.path_of(side);
        let caret_line = editor.caret().line;
        let (start, end) = editor.selected_range();
        let selection = (start < end).then_some(start..end);
        let title = SideText::title(path.as_deref(), selection.is_some(), cx);
        let shown = match (viewer.document_of(side), selection) {
            (Some((source, None)), None) => DiffSide::document(&source, title),
            (Some((source, Some(part))), None) => DiffSide::part_of(&source, part, title),
            (Some((source, part)), Some(own)) => {
                let before = part.map_or(0, |part| part.start);
                DiffSide::part_of(&source, before + own.start..before + own.end, title)
            }
            (None, own) => SideText::own_text(editor, own, viewer.is_editable(side), title),
        };
        SideText { shown, path, caret_line }
    }

    /// The file whose text a side shows, in whichever revision.
    fn path_of(&self, side: usize) -> Option<jolt_util::machine_path::MachinePathBuf> {
        self.revisions[side].as_ref().map(|(_, path)| path.clone())
    }

    /// Whether a side's text can be annotated (`AnnotateDiffViewerAction.createTwosideAnnotationsLoader`).
    fn has_history(&self, side: usize, cx: &mut App) -> impl Future<Output = bool> + use<> {
        let info = match &self.revisions[side] {
            Some((revision @ (Revision::Commit(_) | Revision::Local), path)) => {
                Some((matches!(revision, Revision::Commit(_)), FileInfo::read(path, None, cx)))
            }
            Some((Revision::Staged, _)) | None => None,
        };
        async move {
            match info {
                Some((is_commit, info)) => {
                    let info = info.await;
                    // `doCreateAnnotationsLoader`.
                    if is_commit { info.is_in_repository() } else { info.has_history() }
                }
                None => false,
            }
        }
    }

    /// Shows who changed a side's lines, once git has told, or hides it (`AnnotateDiffViewerAction.perform`).
    fn toggle_annotation(&mut self, side: usize, cx: &mut Context<Self>) {
        let editor = self.viewer.read(cx).editors()[side].clone();
        if editor.read(cx).has_annotation() {
            editor.update(cx, |editor, cx| editor.set_annotation(None, cx));
            return;
        }
        self.annotate(side, editor, cx);
    }

    fn annotate(&self, side: usize, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let Some((revision, path)) = self.revisions[side].clone() else { return };
        let revision = match revision {
            Revision::Commit(hash) => Some(hash),
            Revision::Local | Revision::Staged => None,
        };
        crate::annotate::annotate(&editor, path, revision, cx);
    }

    /// The sides whose lines are annotated (`ViewerAnnotatorFactory.rememberShownAnnotations`).
    pub(crate) fn annotated_sides(&self, cx: &App) -> [bool; 2] {
        self.viewer.read(cx).editors().each_ref().map(|editor| editor.read(cx).has_annotation())
    }

    /// Annotates these again (`showRememberedAnnotations`).
    pub(crate) fn annotate_sides(&self, sides: [bool; 2], cx: &mut Context<Self>) {
        for side in (0..2).filter(|side| sides[*side]) {
            self.annotate(side, self.viewer.read(cx).editors()[side].clone(), cx);
        }
    }
}

impl SideText {
    /// The text of an editor without a file.
    pub(crate) fn of_viewer(editor: &Editor, cx: &App) -> Self {
        let (start, end) = editor.selected_range();
        let selection = (start < end).then_some(start..end);
        let title = Self::title(None, selection.is_some(), cx);
        Self { shown: Self::own_text(editor, selection, false, title), path: None, caret_line: editor.caret().line }
    }

    fn own_text(editor: &Editor, selection: Option<std::ops::Range<usize>>, is_editable: bool, title: DiffTitle) -> DiffSide {
        let Some(own) = selection else { return DiffSide::text(editor.text(), is_editable, title) };
        let (first_line, inspected) = (editor.document().position_of(own.start).0, jolt_editor::Inspected::Not);
        let text = editor.document().text(own.start, own.end);
        DiffSide { first_line, inspected, ..DiffSide::text(text, false, title) }
    }

    /// `DiffRequestFactoryImpl.getContentTitle` for a file's text, or "Editor", and whether it is of a selection.
    pub(super) fn title(path: Option<&jolt_util::machine_path::MachinePath>, is_selection: bool, cx: &App) -> DiffTitle {
        let title = match path {
            Some(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("{name} ({})", path.parent().unwrap_or(path).display())
            }
            None => message(DIFF_BUNDLE, "diff.content.editor.content.title", &[], cx).to_string(),
        };
        let title = match is_selection {
            true => message(DIFF_BUNDLE, "diff.content.selection.from.file.content.title", &[&title], cx).to_string(),
            false => title,
        };
        DiffTitle { revision: title, ..Default::default() }
    }
}

/// `LocalTrackerDiffUtil.createTrackerEditorPopupActions`, for a file of a change list. The parts of a file can't be in different
/// change lists yet.
fn changelist_items(viewer: &SimpleDiffViewer, side: usize, cx: &App) -> Vec<MenuEntry> {
    let list = viewer.change_list();
    if list == ChangeList::None {
        return Vec::new();
    }
    let has_changes = viewer.has_selected_change(side, cx);
    let mut to_changelist = MenuItem {
        unported: true,
        shortcut: ActionShortcuts::text("Vcs.MoveChangedLinesToChangelist", cx).map(Into::into),
        ..MenuItem::new("Vcs.MoveChangedLinesToChangelist", message(ACTIONS_BUNDLE, "action.ChangesView.Move.text", &[], cx))
    };
    to_changelist.enabled = has_changes;
    let mut items = vec![to_changelist];
    if list.included().is_some() {
        let selected = viewer.selected_tracked(side, cx);
        for (id, includes) in INCLUDE {
            let verb = id.trim_start_matches("Vcs.Diff.");
            let text = match selected {
                None => message(ACTIONS_BUNDLE, &format!("action.{id}.text"), &[], cx),
                Some(selected) if selected.is_partial => {
                    let args = [selected.splits.to_string(), selected.lines.to_string()];
                    message(ACTIONS_BUNDLE, &format!("action.{id}.template.text"), &args.each_ref().map(String::as_str), cx)
                }
                Some(_) => message("messages.VcsBundle", &format!("changes.{verb}.chunks.action.text"), &[], cx),
            };
            // `ActionUtil.copyFrom`.
            let shortcut = ActionShortcuts::text(id, cx).map(Into::into);
            let enabled = selected.is_some_and(|selected| if includes { selected.has_excluded } else { selected.has_included });
            items.push(MenuItem { enabled, shortcut, ..MenuItem::new(id, text) });
        }
    }
    items.into_iter().map(MenuEntry::Item).collect()
}

/// `MyToggleExpandByDefaultAction` and, with both sides, `addTwoSideSettingsActions`.
pub(super) fn settings_items(two_sides: bool, settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let collapse = toggle(COLLAPSE_UNCHANGED, message(DIFF_BUNDLE, "collapse.unchanged.fragments", &[], cx), !settings.expand_by_default);
    let mut items: Vec<_> = settings.context_range.map(|_| MenuEntry::Item(collapse)).into_iter().collect();
    if two_sides {
        items.extend(two_side_items(settings, cx));
    }
    items
}

/// `SimpleDiffViewer.addTwoSideSettingsActions`.
pub(super) fn two_side_items(settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let TextDiffSettings { align_changes, sync_scroll, .. } = settings;
    let align = toggle(ALIGN_CHANGES, ActionTexts::text(ALIGN_CHANGES, None, cx).unwrap_or_default(), align_changes);
    // `ToggleAutoScrollAction.update`: aligned sides always scroll together.
    let synchronize = toggle(SYNCHRONIZE_SCROLLING, message(DIFF_BUNDLE, "synchronize.scrolling", &[], cx), sync_scroll || align_changes);
    [align, MenuItem { enabled: !align_changes, ..synchronize }].map(MenuEntry::Item).to_vec()
}

/// `SetEditorSettingsActionGroup.AppearanceGroup`, as the context menus have it.
fn appearance_items(settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let mut entries = vec![MenuEntry::Header(message(DIFF_BUNDLE, "settings.appearance", &[], cx))];
    entries.extend(appearance_toggles(settings, cx));
    entries.push(MenuEntry::Item(MenuItem {
        submenu: Some(breadcrumbs_items(settings, cx)),
        ..MenuItem::new("EditorBreadcrumbsSettings", message(ACTIONS_BUNDLE, "group.EditorBreadcrumbsSettings.text", &[], cx))
    }));
    entries
}

/// Its toggles, but for the highlighting level, which the registry hides (`diff.highlighting.level.visible`).
pub(super) fn appearance_toggles(mut settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for id in [
        "EditorToggleShowWhitespaces",
        "EditorToggleShowLineNumbers",
        "EditorToggleShowGutterIcons",
        "EditorToggleShowIndentLines",
        "EditorToggleUseSoftWraps",
    ] {
        let checked = settings.option(id).is_some_and(|option| *option);
        entries.push(MenuEntry::Item(toggle(id, ActionTexts::text(id, None, cx).unwrap_or_default(), checked)));
    }
    entries
}

/// `EditorBreadcrumbsPlacementGroup`.
pub(super) fn breadcrumbs_items(settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
    let chosen = settings.breadcrumbs;
    let items = BreadcrumbsPlacement::ALL.map(|placement| toggle(placement.action(), text(placement.action()), placement == chosen));
    items.map(MenuEntry::Item).to_vec()
}
