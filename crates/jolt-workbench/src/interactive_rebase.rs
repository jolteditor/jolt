// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/interactive/dialog/GitInteractiveRebaseDialog.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/GitRebaseCommitsTableView.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/ChangeEntryStateActions.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/AnActionOptionButton.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/view/MoveTableItemRunnable.kt

//! The dialog of an interactive rebase: the commits, the oldest first, that can be reordered, dropped, put together and given other
//! messages, beside what the selected ones change.

mod cells;
mod commands;
mod message_editor;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, IntoElement, Keystroke, ParentElement as _, Pixels, Point, Render, Size,
    Styled as _, Subscription, Window, div, px,
};
use jolt_git::{Commit, RebaseEntry};
use jolt_settings::{ProjectProperties, kept_splitter};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::button::{Button, OptionButton, OptionList};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, SouthInsets};
use jolt_ui::link_label::LinkLabel;
use jolt_ui::list_popup::{ListItem, ListStyle, PopupWindow};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::table::{Table, TableColumn, TableEvent, TableLook};
use jolt_ui::text_metrics::centered;
use jolt_ui::toolbar_decorator::{DecoratorButton, ExtraAction, ToolbarDecorator, presses};
use jolt_ui::{ActiveTheme as _, current_theme};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::commit_message::CommitMessage;
use crate::full_commit_details::FullCommitDetails;
use crate::git::Repository;
use crate::main_menu::{git_message, message};
use crate::rebase_todo::{TodoList, TodoModel};
use message_editor::Editing;

const GIT: &str = "messages.GitBundle";
/// `DIALOG_WIDTH`, `DIALOG_HEIGHT`.
const SIZE: Size<f32> = Size { width: 1000., height: 550. };
/// `DETAILS_PROPORTION`.
const SPLITTER: &str = "Git.Interactive.Rebase.Details.Proportion";
/// `CommitMessageCellEditor.COMMIT_MESSAGE_HEIGHT_KEY`.
const MESSAGE_HEIGHT: &str = "Git.Interactive.Rebase.Dialog.Commit.Message.Height";
/// The table's columns.
const ICON_COLUMN: usize = 0;
const SUBJECT_COLUMN: usize = 1;
/// `JButton.adjustForToolbar`'s height, `withLeftToolbarBorder`, and `resetEntriesLabelPanel`'s border.
const BUTTON_HEIGHT: f32 = 28.;
const BUTTON_GAP: f32 = 6.;
const LINK_INSETS: (f32, f32) = (5., 10.);

/// What can be done to the selected commits (`ChangeEntryStateSimpleAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Pick,
    Edit,
    Reword,
    Squash,
    Fixup,
    Drop,
}

impl Action {
    /// In the order of the popup menu.
    const ALL: [Self; 6] = [Self::Pick, Self::Edit, Self::Reword, Self::Squash, Self::Fixup, Self::Drop];

    fn text(self, cx: &App) -> String {
        let key = match self {
            Self::Pick => "rebase.entry.action.name.pick",
            Self::Edit => "rebase.interactive.dialog.stop.to.edit.text",
            Self::Reword => "rebase.entry.action.name.reword",
            Self::Squash => "rebase.entry.action.name.squash",
            Self::Fixup => "rebase.entry.action.name.fixup",
            Self::Drop => "rebase.entry.action.name.drop",
        };
        message(GIT, key, &[], cx)
    }

    fn icon(self) -> Option<&'static str> {
        match self {
            Self::Pick => Some("expui/vcs/revert.svg"),
            Self::Edit => Some("expui/run/pause.svg"),
            _ => None,
        }
    }

    /// The other action whose shortcuts it has, too, before its own.
    fn alias(self) -> Option<&'static str> {
        match self {
            Self::Reword => Some("Git.Reword.Commit"),
            Self::Drop => Some("$Delete"),
            _ => None,
        }
    }

    /// Alt and the action's mnemonic.
    fn key(self) -> Keystroke {
        let key = match self {
            Self::Pick => "alt-p",
            Self::Edit => "alt-e",
            Self::Reword => "alt-r",
            Self::Squash => "alt-s",
            Self::Fixup => "alt-f",
            Self::Drop => "alt-d",
        };
        Keystroke::parse(key).expect("a key")
    }

    fn is_pressed(self, stroke: &Keystroke, cx: &App) -> bool {
        let own = self.key();
        (own.key == stroke.key && own.modifiers == stroke.modifiers)
            || self.alias().is_some_and(|alias| ActionKeystrokes::matches(alias, stroke, cx))
    }

    /// The rows it is for, if it can be done to those selected (`isEntryActionEnabled`).
    fn rows(self, model: &TodoModel, selection: &[usize]) -> Option<Vec<usize>> {
        let is_enabled = match self {
            Self::Pick => model.can_pick(selection),
            Self::Edit => model.can_edit(selection),
            Self::Reword => selection.len() == 1 && model.can_reword(selection[0]),
            Self::Drop => model.can_drop(selection),
            Self::Squash | Self::Fixup => return model.to_unite(selection),
        };
        is_enabled.then(|| selection.to_vec())
    }
}

/// What the table shows.
struct State {
    list: TodoList,
    editing: Option<Editing>,
    /// `savedHeight`: that of a row while its message is edited.
    height: f32,
    /// The heights of the rows that are edited or were.
    heights: HashMap<usize, f32>,
}

pub(crate) struct InteractiveRebaseDialog {
    root: MachinePathBuf,
    state: Rc<RefCell<State>>,
    table: Entity<Table>,
    commits: HashMap<String, Commit>,
    /// `commitMessageForEntry`: a commit's field stays, and with it what can be undone there.
    fields: HashMap<String, Entity<CommitMessage>>,
    details: Entity<FullCommitDetails>,
    /// Whether the link that resets the list shows, and whether closing the dialog loses changes.
    can_reset: bool,
    is_changed: bool,
    /// The change of an edited row's height with the mouse: where that is, and the height without limits.
    resizing: Option<(Pixels, f32)>,
    menu: ContextMenu,
    options: Option<PopupWindow>,
    _keys: Subscription,
}

impl InteractiveRebaseDialog {
    fn new(
        repository: Repository,
        root: &MachinePath,
        commits: Vec<Commit>,
        model: TodoModel,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let height = ProjectProperties::get(root, MESSAGE_HEIGHT).and_then(|value| value.as_f64()).map_or(0., |value| value as f32);
        let height = height.max(message_editor::LEAST_HEIGHT);
        let state = Rc::new(RefCell::new(State { list: TodoList::new(model), editing: None, height, heights: HashMap::new() }));
        let dialog = cx.weak_entity();
        let table = cx.new(|cx| list_table(&state, dialog, cx));
        cx.subscribe_in(&table, window, Self::table_changed).detach();
        let (project, dialog) = (root.to_owned(), cx.entity_id());
        let details = cx.new(|cx| FullCommitDetails::new(repository, project, dialog, cx));
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if this.update(cx, |this, cx| this.key(&event.keystroke, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Self {
            root: root.to_owned(),
            state,
            table,
            commits: commits.into_iter().map(|commit| (commit.hash.clone(), commit)).collect(),
            fields: HashMap::new(),
            details,
            can_reset: false,
            is_changed: false,
            resizing: None,
            menu: ContextMenu::default(),
            options: None,
            _keys: keys,
        }
    }

    /// Shows the list that `model` makes of `commits`, the oldest first, and gives what is to be done to `done` once that is confirmed.
    pub fn show(
        repository: Repository,
        root: &MachinePath,
        commits: Vec<Commit>,
        model: TodoModel,
        window: &mut Window,
        done: impl FnOnce(Vec<RebaseEntry>, &mut App) + 'static,
        cx: &mut App,
    ) {
        let content = cx.new(|cx| Self::new(repository, root, commits, model, window, cx));
        let (editing, asking) = (content.clone(), content.downgrade());
        let start = DialogButton::default(git_message("rebase.interactive.dialog.start.rebase", cx));
        // `DialogStyle.COMPACT`.
        let options = DialogOptions {
            content_border: false,
            south_insets: SouthInsets::COMPACT,
            content_min_size: Some(Size::default()),
            buttons: vec![DialogButton::new("Cancel"), start.enabled_when(move |cx| editing.read(cx).state.borrow().editing.is_none())],
            help: Some("reference.VersionControl.Git.RebaseCommits"),
            focus: Some(content.read(cx).table.focus_handle(cx)),
            place: Some(jolt_settings::window_state::dialog_place(root, "Git.Interactive.Rebase.Dialog", window, cx)),
            before_close: Some(Rc::new(move |result, window, cx| {
                result == DialogResult::Button(1) || asking.update(cx, |this, cx| this.may_cancel(window, cx)).unwrap_or(true)
            })),
            ..DialogOptions::new(git_message("rebase.interactive.dialog.title", cx), content.clone(), SIZE)
        };
        let closed = move |result, cx: &mut App| {
            if result == DialogResult::Button(1) {
                let entries = content.read(cx).state.borrow().list.model().entries();
                done(entries, cx);
            }
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    /// `doCancelAction`: asks whether to lose what was changed.
    fn may_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_typed = self.typed_text(cx).is_some();
        if !self.is_changed && !is_typed {
            return true;
        }
        let options = AlertOptions {
            title: git_message("rebase.interactive.dialog.discard.modifications.cancel", cx).into(),
            message: git_message("rebase.interactive.dialog.discard.modifications.message", cx).into(),
            options: vec![
                git_message("rebase.interactive.dialog.discard.modifications.discard", cx).into(),
                git_message("rebase.interactive.dialog.discard.modifications.continue", cx).into(),
            ],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let (this, dialog) = (cx.weak_entity(), window.window_handle());
        let answered = move |chosen: Option<usize>, cx: &mut App| {
            if chosen != Some(0) {
                return;
            }
            let forget = |this: &mut Self, _: &mut Context<Self>| {
                this.is_changed = false;
                this.state.borrow_mut().editing = None;
            };
            this.update(cx, forget).ok();
            dialog.update(cx, |_, window, cx| DialogWrapper::close_window(DialogResult::Cancel, window, cx)).ok();
        };
        AlertDialog::show(options, window, answered, cx);
        false
    }

    /// The selected rows, from the top.
    fn selection(&self, cx: &App) -> Vec<usize> {
        self.table.read(cx).selected_rows()
    }

    fn rows_for(&self, action: Action, cx: &App) -> Option<Vec<usize>> {
        let state = self.state.borrow();
        let selection = self.selection(cx);
        if state.editing.is_some() || selection.is_empty() { None } else { action.rows(state.list.model(), &selection) }
    }

    /// The list is another one than it was.
    fn changed(&mut self, cx: &mut Context<Self>) {
        (self.can_reset, self.is_changed) = (true, true);
        self.table.update(cx, |table, cx| table.rows_updated(cx));
        cx.notify();
    }

    /// The lines that are selected, by what they are for.
    fn selected_entries(&self, cx: &App) -> Vec<String> {
        let state = self.state.borrow();
        self.selection(cx).into_iter().map(|row| state.list.model().elements()[row].entry.commit.clone()).collect()
    }

    fn select_entries(&mut self, entries: &[String], cx: &mut Context<Self>) {
        let rows: Vec<usize> = {
            let state = self.state.borrow();
            let is_selected = |element: &crate::rebase_todo::Element| entries.contains(&element.entry.commit);
            state.list.model().elements().iter().enumerate().filter(|(_, element)| is_selected(element)).map(|(row, _)| row).collect()
        };
        self.table.update(cx, |table, cx| table.select_rows(&rows, cx));
    }

    fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.rows_for(action, cx) else { return };
        let selected = self.selected_entries(cx);
        if action == Action::Reword {
            self.changed(cx);
            return self.edit_message(rows[0], window, cx);
        }
        let root = self.state.borrow_mut().list.update(|model| match action {
            Action::Pick => {
                model.pick(&rows);
                None
            }
            Action::Edit => {
                model.edit(&rows);
                None
            }
            Action::Drop => {
                model.drop(&rows);
                None
            }
            Action::Fixup => {
                model.unite(&rows);
                None
            }
            Action::Squash | Action::Reword => Some(model.squash(&rows)),
        });
        self.changed(cx);
        if let Some(root) = root {
            self.edit_message(root, window, cx);
        }
        // `restoreSelection`, also while the message of squashed commits is edited.
        self.select_entries(&selected, cx);
    }

    /// `MoveTableItemRunnable`: moves the selected lines, and goes on editing one.
    fn move_selected(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let edited = self.state.borrow().editing.as_ref().map(|editing| editing.row);
        self.apply_message(window, cx);
        let mut rows = self.selection(cx);
        let count = self.state.borrow().list.model().elements().len();
        if !Self::can_move(&rows, by, count) {
            return;
        }
        if by > 0 {
            rows.reverse();
        }
        let selected = self.selected_entries(cx);
        self.state.borrow_mut().list.update(|model| {
            for row in rows {
                model.exchange(row, row.saturating_add_signed(by));
            }
        });
        self.changed(cx);
        self.select_entries(&selected, cx);
        self.table.update(cx, |table, cx| table.scroll_selection_to_visible(cx));
        if let Some(row) = edited.and_then(|row| row.checked_add_signed(by)).filter(|row| *row < count) {
            self.edit_message(row, window, cx);
        }
    }

    fn can_move(rows: &[usize], by: isize, count: usize) -> bool {
        match (rows.first(), rows.last()) {
            (Some(first), Some(last)) => {
                if by < 0 {
                    *first > 0
                } else {
                    *last + 1 < count
                }
            }
            _ => false,
        }
    }

    fn step(&mut self, step: fn(&mut TodoList) -> bool, cx: &mut Context<Self>) {
        let selected = self.selected_entries(cx);
        let is_other = step(&mut self.state.borrow_mut().list);
        if is_other {
            self.changed(cx);
            self.select_entries(&selected, cx);
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reset = |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.state.borrow_mut().list.reset();
            this.changed(cx);
            this.can_reset = false;
        };
        self.cancel_message(reset, window, cx);
    }

    /// The shortcuts of the list and of the message in it, before those of the components.
    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_edited = self.state.borrow().editing.is_some();
        // The table's shortcuts, which its editor has, too.
        if self.table.focus_handle(cx).contains_focused(window, cx) || is_edited {
            for (button, by) in [(DecoratorButton::Up, -1), (DecoratorButton::Down, 1)] {
                if presses(button, stroke, cx) {
                    self.move_selected(by, window, cx);
                    return true;
                }
            }
        }
        if is_edited {
            return self.message_key(stroke, window, cx);
        }
        if !self.table.focus_handle(cx).is_focused(window) {
            return false;
        }
        // The search has a use for it, too.
        if self.table.read(cx).is_searching() && ["backspace", "delete"].contains(&stroke.key.as_str()) {
            return false;
        }
        if ActionKeystrokes::matches("$Undo", stroke, cx) {
            self.step(TodoList::undo, cx);
        } else if ActionKeystrokes::matches("$Redo", stroke, cx) {
            self.step(TodoList::redo, cx);
        } else if ActionKeystrokes::matches("Diff.ShowDiff", stroke, cx) {
            self.details.update(cx, |details, cx| details.show_diff(cx));
        } else if let Some(action) = Action::ALL.into_iter().find(|action| action.is_pressed(stroke, cx)) {
            if self.rows_for(action, cx).is_none() {
                return false;
            }
            self.perform(action, window, cx);
        } else {
            return false;
        }
        true
    }

    fn table_changed(&mut self, _: &Entity<Table>, event: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TableEvent::SelectionChanged(_) => {
                let commits = self.selected_entries(cx).iter().filter_map(|hash| self.commits.get(hash).cloned()).collect();
                self.details.update(cx, |details, cx| details.show(commits, cx));
                cx.notify();
            }
            // `CommitMessageCellEditor.isCellEditable`.
            TableEvent::CellPressed(row, column, clicks, _) if *clicks >= 2 && message_editor::is_editable(*column) => {
                if self.selection(cx).len() == 1 && self.state.borrow().list.model().can_reword(*row) {
                    self.edit_message(*row, window, cx);
                }
            }
            TableEvent::RowsExchanged(row, other) => {
                let (row, other) = (*row, *other);
                self.apply_message(window, cx);
                self.state.borrow_mut().list.update(|model| model.exchange(row, other));
                self.changed(cx);
            }
            TableEvent::ContextMenu(position) => self.show_menu(*position, window, cx),
            _ => {}
        }
    }

    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries: Vec<MenuEntry> = Action::ALL
            .into_iter()
            .map(|action| {
                let mut item = MenuItem::new(format!("{action:?}"), action.text(cx));
                item.icon = action.icon().map_or(MenuIcon::None, |icon| MenuIcon::Path(icon.into()));
                item.shortcut = Self::shortcut_text(action, cx);
                item.set_enabled(self.rows_for(action, cx).is_some());
                MenuEntry::Item(item)
            })
            .collect();
        let mut commands = MenuItem::new("commands", git_message("rebase.interactive.dialog.view.git.commands.text", cx));
        commands.set_enabled(true);
        entries.extend([MenuEntry::Separator, MenuEntry::Item(commands)]);
        let choose = |this: &mut Self, id: gpui::SharedString, window: &mut Window, cx: &mut Context<Self>| match Action::ALL
            .into_iter()
            .find(|action| format!("{action:?}") == id.as_ref())
        {
            Some(action) => this.perform(action, window, cx),
            None => commands::show(this.state.borrow().list.model(), &this.root, window, cx),
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, choose, window, cx);
    }

    /// The first of an action's shortcuts, as menus and tooltips show it.
    fn shortcut_text(action: Action, cx: &App) -> Option<gpui::SharedString> {
        let own = || {
            let key = action.key();
            jolt_ui::keymap_text::shortcut_text(&[(false, true, false, false, &key.key)]).into()
        };
        Some(action.alias().and_then(|alias| ActionShortcuts::text(alias, cx)).unwrap_or_else(own))
    }

    /// The buttons over the list (`ToolbarDecorator`), and the link that resets it.
    fn render_actions(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let rows = self.selection(cx);
        let count = self.state.borrow().list.model().elements().len();
        let mut panel = ToolbarDecorator::buttons_only("rebase-actions")
            .button(
                DecoratorButton::Up,
                Self::can_move(&rows, -1, count),
                cx.listener(|this, _, window, cx| this.move_selected(-1, window, cx)),
            )
            .button(
                DecoratorButton::Down,
                Self::can_move(&rows, 1, count),
                cx.listener(|this, _, window, cx| this.move_selected(1, window, cx)),
            );
        for action in [Action::Pick, Action::Edit] {
            let perform = Self::performing(action, window, cx);
            let perform = move |_: &Bounds<Pixels>, window: &mut Window, cx: &mut App| perform(window, cx);
            let button = ExtraAction::new(action.icon().unwrap_or_default(), action.text(cx), perform);
            panel = panel.extra_action(button.shortcut(Some(action.key())).enabled(self.rows_for(action, cx).is_some()));
        }
        panel = panel.separator();
        for action in [Action::Reword, Action::Squash, Action::Drop] {
            // `setMnemonic`: its first letter.
            let (text, enabled) = (format!("\u{1B}{}", action.text(cx)), self.rows_for(action, cx).is_some());
            let (perform, this, dialog) = (Self::performing(action, window, cx), cx.weak_entity(), window.window_handle());
            let width = match action {
                Action::Squash => OptionButton::width(&text, window, cx),
                _ => Button::width(&text, window, cx),
            };
            let render = move |_: &mut Window, _: &mut App| {
                let (perform, opening) = (perform.clone(), this.clone());
                let click = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| perform(window, cx);
                let id = format!("rebase-{action:?}");
                let button = if action == Action::Squash {
                    let open = move |arrow: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                        opening.update(cx, |this, cx| this.show_options(arrow, dialog, window, cx)).ok();
                    };
                    let button = OptionButton::new(gpui::SharedString::from(id), text.clone()).enabled(enabled).focusable(false);
                    button.laid_out_height(BUTTON_HEIGHT).on_click(click).on_arrow(open).into_any_element()
                } else {
                    let button = Button::new(gpui::SharedString::from(id), text.clone()).enabled(enabled).focusable(false);
                    button.laid_out_height(BUTTON_HEIGHT).on_click(click).into_any_element()
                };
                div().h(px(BUTTON_HEIGHT)).pl(px(BUTTON_GAP)).child(button).into_any_element()
            };
            panel = panel.custom(width + BUTTON_GAP, BUTTON_HEIGHT, render);
        }
        if self.can_reset {
            let text = git_message("rebase.interactive.dialog.reset.link.text", cx);
            let link = LinkLabel::new("rebase-reset", text.clone()).on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)));
            let (width, height) = LinkLabel::size(&text, false, window, cx);
            let place = div().absolute().left(px(LINK_INSETS.0)).top(px(centered(BUTTON_HEIGHT, height))).child(link);
            panel = panel.at_end(div().relative().h_full().w(px(LINK_INSETS.0 + width.ceil() + LINK_INSETS.1)).child(place));
        } else {
            // The panel around the hidden link keeps its border's room.
            panel = panel.at_end(div().w(px(LINK_INSETS.0 + LINK_INSETS.1)));
        }
        panel.actions_panel(cx).0
    }

    /// Performs an action in the dialog's `window`, also for a button in the popup of those that don't fit in the toolbar, which is a
    /// window of its own.
    fn performing(action: Action, window: &Window, cx: &mut Context<Self>) -> Rc<dyn Fn(&mut Window, &mut App)> {
        let (this, dialog) = (cx.weak_entity(), window.window_handle());
        Rc::new(move |window, cx| {
            if window.window_handle() == dialog {
                this.update(cx, |this, cx| this.perform(action, window, cx)).ok();
            } else {
                dialog.update(cx, |_, window, cx| this.update(cx, |this, cx| this.perform(action, window, cx)).ok()).ok();
            }
        })
    }

    /// The Squash button's other action, Fixup, over the `window` that the button is in.
    fn show_options(&mut self, arrow: Bounds<Pixels>, dialog: gpui::AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) {
        let width = OptionButton::width(&Action::Squash.text(cx), window, cx);
        let list = OptionList::default();
        let (origin, style) = list.place(width, arrow, cx);
        // `adjustForToolbar`: the button's border has no insets to take off.
        let style = ListStyle { min_width: width, ..style };
        let shortcut = Self::shortcut_text(Action::Fixup, cx);
        let item = ListItem { shortcut, ..ListItem::new("fixup", Action::Fixup.text(cx)) };
        let item = item.enabled(self.rows_for(Action::Fixup, cx).is_some());
        let this = cx.weak_entity();
        let choose = move |_, cx: &mut App| {
            let perform = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.perform(Action::Fixup, window, cx)).ok();
            };
            dialog.update(cx, perform).ok();
        };
        let origin = window.bounds().origin + origin;
        self.options = Some(PopupWindow::open(None, list.entries([item]), style, origin, window, choose, cx));
    }
}

/// `GitRebaseCommitsTableView`.
fn list_table(state: &Rc<RefCell<State>>, dialog: gpui::WeakEntity<InteractiveRebaseDialog>, cx: &mut Context<Table>) -> Table {
    let columns = vec![TableColumn::new("", cells::ICON_COLUMN).limits(cells::ICON_COLUMN, cells::ICON_COLUMN), TableColumn::new("", 75.)];
    let focus: Rc<std::cell::OnceCell<gpui::FocusHandle>> = Default::default();
    let (shown, of_table) = (state.clone(), focus.clone());
    let renderer = move |row: usize, column: usize, cell: jolt_ui::table::CellState, window: &mut Window, cx: &mut App| {
        let shown = shown.borrow();
        let model = shown.list.model();
        if row >= model.elements().len() {
            return jolt_ui::tree::paint_nothing();
        }
        let edited = shown.editing.as_ref().filter(|editing| editing.row == row);
        let height = shown.heights.get(&row).copied().unwrap_or_else(|| Table::row_height(cx));
        let theme = cx.theme();
        let usual = current_theme::table::background(theme);
        if column == ICON_COLUMN {
            let is_focused = of_table.get().is_some_and(|focus| jolt_ui::popup_window::has_focus(focus, window));
            let background = match cell.selected && edited.is_none() {
                true => current_theme::table::selection_background(theme, is_focused),
                false => usual,
            };
            let icon = cells::icon_cell(model, row, height, background);
            // The row's selection stays under the editor alone.
            let is_edited = edited.is_some();
            return Rc::new(move |window: &mut Window, cx: &mut App| {
                let icon = icon(window, cx);
                if is_edited { div().size_full().bg(usual).child(icon).into_any_element() } else { icon }
            });
        }
        if let Some(editing) = edited {
            return jolt_ui::tree::paint_once(editing.render(dialog.clone(), cx));
        }
        let mut text = cells::subject_text(model, row, height, cell.foreground, cx);
        if let Some(matcher) = &cell.speed_search {
            // The search looks through what git's list says (`GitRebaseEntry.toString`), the matches show in the subject.
            text = text.highlight_matches(1, &matcher.matching_fragments(&cells::subject(model, row)).unwrap_or_default());
        }
        cells::subject_cell(model, row, height, text)
    };
    let mut table = Table::new(columns, renderer, cx);
    focus.get_or_init(|| table.focus_handle(cx));
    table.set_look(TableLook { header: false, ..Default::default() });
    table.set_multiple_selection();
    table.set_popup_menu(true);
    let measured = state.clone();
    table.set_cell_width(move |row, column, window, cx| {
        let state = measured.borrow();
        let model = state.list.model();
        let is_edited = state.editing.as_ref().is_some_and(|editing| editing.row == row);
        if column == ICON_COLUMN || is_edited || row >= model.elements().len() {
            return 0.;
        }
        cells::subject_text(model, row, cells::CELL_HEIGHT, gpui::black(), cx).preferred_width(window, cx)
    });
    let searched = state.clone();
    table.set_search_text(move |row, _| {
        let state = searched.borrow();
        let model = state.list.model();
        let element = model.elements().get(row)?;
        Some(format!("{} {} {}", element.action.command(), element.entry.commit, cells::subject(model, row)))
    });
    table.set_row_dragging(|_, _, _| true);
    table.set_row_count(state.borrow().list.model().elements().len(), cx);
    table
}

impl Render for InteractiveRebaseDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.render_actions(window, cx);
        let list = div()
            .size_full()
            .flex()
            .flex_col()
            .child(actions)
            .child(div().flex_1().min_h_0().bg(current_theme::table::background(cx.theme())).child(self.table.clone()));
        let splitter = kept_splitter("rebase-splitter", false, (SPLITTER, 0.5), list, self.details.clone());
        let content = div().relative().size_full().child(splitter).children(self.menu.render(window));
        self.with_message_keys(content, cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
    use jolt_git::RebaseAction;

    use super::*;
    use crate::test_support::{commit, load_texts, repository};

    /// The dialog for four commits, and what it gave once confirmed.
    struct Shown {
        _folder: tempfile::TempDir,
        dialog: AnyWindowHandle,
        cx: VisualTestContext,
        done: Rc<RefCell<Option<Vec<RebaseEntry>>>>,
        subjects: HashMap<String, String>,
    }

    impl Shown {
        fn open(cx: &mut TestAppContext) -> Self {
            cx.update(|cx| {
                jolt_ui::init("Islands Dark", cx).expect("the theme");
                load_texts(cx);
                jolt_ui::table::bind_keys(cx);
                let keys = |id: &str| match id {
                    "$Undo" => vec!["cmd-z".to_owned()],
                    "$Redo" => vec!["cmd-shift-z".to_owned()],
                    "$Delete" => vec!["delete".to_owned()],
                    "Git.Reword.Commit" => vec!["f2".to_owned()],
                    _ => Vec::new(),
                };
                cx.set_global(ActionKeystrokes(Rc::new(keys)));
            });
            let (folder, repository) = repository(&[("a", "0\n")]);
            for (index, message) in ["one", "two", "three", "four"].into_iter().enumerate() {
                commit(MachinePath::new(folder.path()), &[("a", &format!("{index} {message}\n"))], message);
            }
            let root = repository.root().to_owned();
            ProjectProperties::keep_in_memory(MachinePath::new(&root));
            let commits = repository.commits_to_rebase(repository.resolve("HEAD~4").as_deref()).expect("the commits");
            let subjects = commits.iter().map(|commit| (commit.hash.clone(), commit.subject.clone())).collect();
            let done: Rc<RefCell<Option<Vec<RebaseEntry>>>> = Default::default();
            let mut cx = cx.add_empty_window().clone();
            let given = done.clone();
            cx.update(|window, cx| {
                let model = TodoModel::new(&commits, false, &[]);
                let done = move |entries, _: &mut App| *given.borrow_mut() = Some(entries);
                let repository = crate::git::Repository::in_folder(MachinePath::new(&root), cx);
                InteractiveRebaseDialog::show(repository, MachinePath::new(&root), commits, model, window, done, cx);
            });
            cx.run_until_parked();
            let dialog = *cx.windows().last().expect("the dialog");
            let mut cx = VisualTestContext::from_window(dialog, &cx);
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked_with_frame();
            Self { _folder: folder, dialog, cx, done, subjects }
        }

        fn press(&mut self, keys: &str) {
            for key in keys.split(' ') {
                self.cx.simulate_keystrokes(key);
                self.cx.run_until_parked_with_frame();
            }
        }

        fn is_open(&self) -> bool {
            self.cx.windows().contains(&self.dialog)
        }

        /// What the confirmed list says.
        fn entries(&self) -> Option<Vec<String>> {
            let done = self.done.borrow();
            let line = |entry: &RebaseEntry| match &entry.action {
                RebaseAction::Reword(message) => format!("reword {}: {message}", self.subjects[&entry.commit]),
                action => format!("{} {}", action.command(), self.subjects[&entry.commit]),
            };
            done.as_ref().map(|entries| entries.iter().map(line).collect())
        }

        fn start(&mut self) -> Vec<String> {
            let started = |window: &mut Window, cx: &mut App| DialogWrapper::close_window(DialogResult::Button(1), window, cx);
            self.cx.update(started);
            self.cx.run_until_parked();
            assert!(!self.is_open());
            self.entries().expect("the entries")
        }
    }

    #[gpui::test]
    fn keys_change_the_list(cx: &mut TestAppContext) {
        let mut shown = Shown::open(cx);
        shown.press("down down alt-f down alt-d down alt-e");
        assert_eq!(shown.start(), ["pick one", "fixup two", "drop three", "edit four"]);

        let mut shown = Shown::open(cx);
        shown.press("down delete cmd-z down delete down delete cmd-z cmd-shift-z");
        assert_eq!(shown.start(), ["pick one", "drop two", "drop three", "pick four"]);
    }

    #[gpui::test]
    fn a_message_is_applied_or_dropped(cx: &mut TestAppContext) {
        let mut shown = Shown::open(cx);
        shown.press("down f2");
        shown.cx.simulate_input("new ");
        // Escape asks first, and "Continue Editing" keeps the text.
        shown.press("escape");
        let question = |shown: &Shown| {
            shown.cx.windows().into_iter().find(|window| *window != shown.dialog && Some(window) != shown.cx.windows().first())
        };
        let asked = question(&shown).expect("the question");
        let mut alert = VisualTestContext::from_window(asked, &shown.cx);
        alert.simulate_keystrokes("escape");
        alert.run_until_parked();
        assert!(question(&shown).is_none());
        shown.press("cmd-enter down f2");
        shown.cx.simulate_input("lost ");
        shown.press("escape");
        let asked = question(&shown).expect("the question");
        let mut alert = VisualTestContext::from_window(asked, &shown.cx);
        alert.simulate_keystrokes("enter");
        alert.run_until_parked();
        assert_eq!(shown.start(), ["reword one: new one", "pick two", "pick three", "pick four"]);
    }

    #[gpui::test]
    fn cancelling_asks_only_after_a_change(cx: &mut TestAppContext) {
        let cancel = |shown: &mut Shown| {
            shown.cx.update(|window, cx| DialogWrapper::close_window(DialogResult::Button(0), window, cx));
            shown.cx.run_until_parked();
        };
        let mut shown = Shown::open(cx);
        cancel(&mut shown);
        assert_eq!((shown.is_open(), shown.entries()), (false, None));

        let mut shown = Shown::open(cx);
        shown.press("down alt-d");
        let before = shown.cx.windows();
        cancel(&mut shown);
        let asked = shown.cx.windows().into_iter().find(|window| !before.contains(window)).expect("the question");
        assert!(shown.is_open());
        let mut alert = VisualTestContext::from_window(asked, &shown.cx);
        alert.simulate_keystrokes("enter");
        alert.run_until_parked();
        assert_eq!((shown.is_open(), shown.entries()), (false, None));
    }
}
