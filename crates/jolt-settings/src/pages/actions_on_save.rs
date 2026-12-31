// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/ActionsOnSaveConfigurable.java
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/ActionOnSaveColumnInfo.kt
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/ActivatedOnColumnInfo.kt
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/SameRendererAndEditorColumnInfo.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveActionInfoBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveActionInfo.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/OptimizeImportsOnSaveActionInfo.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/CodeCleanupOnSaveActionInfo.java

//! Tools | Actions on Save: what the project's files go through as they are saved.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement, Pixels,
    Render, SharedString, Styled, WeakEntity, Window, div, px,
};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree, CheckboxTreePopup, PopupClosed};
use jolt_ui::drop_down_link::DropDownLink;
use jolt_ui::form_layout::{Cell, DEFAULT_GAP, Row, layout};
use jolt_ui::java2d::RectOutline;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionShortcuts, ContextMenu};
use jolt_ui::table::{CellState, Table, TableColumn, TableLook};
use jolt_ui::text_metrics::{clip_string, java_string_width};
use jolt_ui::tree::{CellPainter, TreeNode};
use jolt_util::machine_path::MachinePathBuf;

use super::completion::GoToPage;
use crate::actions_on_save::{ActionsOnSave, ApplicableTypes, FileTypeChoice, RunOnSave, TypedAction};
use crate::text::message;

pub const ID: &str = "actions.on.save";
/// `CodeStyleSchemesConfigurable` and `InspectionToolsConfigurable`.
const CODE_STYLE: &str = "preferences.sourceCode";
const INSPECTIONS: &str = "Errors";

const IDE: &str = "messages.IdeBundle";
const CODE_INSIGHT: &str = "messages.CodeInsightBundle";
/// `LEFT_RIGHT_INSET`.
const SIDE_INSET: f32 = 8.;
/// `UIUtil.DEFAULT_VGAP`.
const LINK_GAP: f32 = 4.;
/// What `TableView.updateColumnSizes` adds for vertical lines.
const VERTICAL_LINES: f32 = 2.;
/// `TableColumn`'s width unless set.
const COLUMN_WIDTH: f32 = 75.;
const WHOLE_FILE: &str = "whole-file";
const CHANGED_LINES: &str = "changed-lines";
const WARNING: &str = "expui/status/warning.svg";

/// The table's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Format,
    OptimizeImports,
    CleanUp,
}

const ACTIONS: [Action; 3] = [Action::Format, Action::OptimizeImports, Action::CleanUp];

impl Action {
    fn name(self, cx: &mut App) -> SharedString {
        let name = match self {
            Self::Format => "reformat.code",
            Self::OptimizeImports => "optimize.imports",
            Self::CleanUp => "run.code.cleanup",
        };
        message(CODE_INSIGHT, &format!("actions.on.save.page.checkbox.{name}"), cx)
    }

    /// The link that shows while the mouse is over the row: its text's key and the page it goes to.
    fn link(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Format => Some(("actions.on.save.page.link.configure.scope", CODE_STYLE)),
            Self::OptimizeImports => None,
            Self::CleanUp => Some(("actions.on.save.page.link.configure.inspections", INSPECTIONS)),
        }
    }

    /// Which types of files it is for, if they can be chosen.
    fn typed(self) -> Option<TypedAction> {
        match self {
            Self::Format => Some(TypedAction::Format),
            Self::OptimizeImports => Some(TypedAction::OptimizeImports),
            Self::CleanUp => None,
        }
    }
}

fn run_of(options: &ActionsOnSave, action: TypedAction) -> &RunOnSave {
    match action {
        TypedAction::Format => &options.format,
        TypedAction::OptimizeImports => &options.optimize_imports,
    }
}

fn run_of_mut(options: &mut ActionsOnSave, action: TypedAction) -> &mut RunOnSave {
    match action {
        TypedAction::Format => &mut options.format,
        TypedAction::OptimizeImports => &mut options.optimize_imports,
    }
}

/// `getFileTypesLinkText`.
fn types_text(run: &RunOnSave, types: &[FileTypeChoice], cx: &mut App) -> SharedString {
    let text = |key: &str, cx: &mut App| message(CODE_INSIGHT, &format!("actions.on.save.page.label.{key}"), cx);
    if run.all_types {
        return text("all.file.types", cx);
    }
    let Some(first) = run.types.first() else { return text("select.file.types", cx) };
    let first = types.iter().find(|choice| choice.name == first).map_or(first.as_str(), |choice| &choice.text);
    match run.types.len() {
        1 => text("one.file.type.selected", cx).replace("{0}", first).into(),
        count => text("many.file.types.selected", cx).replace("{0}", first).replace("{1}", &(count - 1).to_string()).into(),
    }
}

/// A node of the tree of file types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    All,
    Type(&'static str),
}

/// What the cells show.
#[derive(Clone)]
struct Shown {
    options: ActionsOnSave,
    /// The types of files that there are, by their actions.
    types: Rc<[(TypedAction, Vec<FileTypeChoice>); 2]>,
    /// Whether the project has a version control system, which knows the changed lines.
    has_vcs: bool,
}

impl Shown {
    fn types(&self, action: TypedAction) -> &[FileTypeChoice] {
        self.types.iter().find(|(of, _)| *of == action).map_or(&[], |(_, types)| types)
    }
}

/// `ActionsOnSaveConfigurable`.
pub struct ActionsOnSavePage {
    root: Option<MachinePathBuf>,
    shown: Shown,
    saved: ActionsOnSave,
    table: Entity<Table>,
    types_popup: Option<Entity<CheckboxTreePopup<Node>>>,
    menu: ContextMenu,
    /// `JBTable` finds the height that its rows need once.
    has_row_height: bool,
}

impl EventEmitter<GoToPage> for ActionsOnSavePage {}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<_> = ACTIONS.iter().map(|action| action.name(cx)).collect();
    hits.push(message(IDE, "actions.on.save.link.configure.autosave.options", cx));
    hits
}

impl ActionsOnSavePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let root = cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone());
        let saved = root.as_deref().map(ActionsOnSave::of).unwrap_or_default();
        let types = [TypedAction::Format, TypedAction::OptimizeImports].map(|action| {
            let types = root.as_deref().map(|root| ApplicableTypes::of(root, action, cx)).unwrap_or_default();
            (action, types)
        });
        let page = cx.weak_entity();
        let measured = page.clone();
        let table = cx.new(|cx| {
            let renderer = move |row: usize, column: usize, state: CellState, _: &mut Window, _: &mut App| {
                let page = page.clone();
                let painter: CellPainter = Rc::new(move |window, cx| Self::cell(&page, ACTIONS[row], column, &state, window, cx));
                painter
            };
            let names = ["actions.on.save.table.column.name.action", "actions.on.save.table.column.name.activated.on"];
            let columns = names.map(|name| TableColumn::new(message(IDE, name, cx), COLUMN_WIDTH));
            let mut table = Table::new(columns.to_vec(), renderer, cx);
            table.set_look(TableLook { selectable: false, reorderable: false, ..Default::default() });
            table.set_expandable_items_enabled(false, cx);
            table.set_cell_width(move |row, column, window, cx| Self::cell_width(&measured, ACTIONS[row], column, window, cx));
            table.set_row_count(ACTIONS.len(), cx);
            table
        });
        let shown = Shown { options: saved.clone(), types: Rc::new(types), has_vcs: false };
        let mut this = Self { root, shown, saved, table, types_popup: None, menu: ContextMenu::default(), has_row_height: false };
        let signing = super::git::read_signing(cx);
        jolt_ui::answers::detach(jolt_ui::answers::then(signing, &mut this, cx, |this, signing, cx| {
            // Only a project in a repository has some.
            this.shown.has_vcs = signing.is_some();
            this.table.update(cx, |_, cx| cx.notify());
            cx.notify();
        }));
        this
    }

    pub fn is_modified(&self, _: &App) -> bool {
        self.shown.options != self.saved
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.root.as_deref().filter(|_| self.is_modified(cx)) {
            self.shown.options.save(root);
        }
        self.saved = self.shown.options.clone();
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved.clone();
        self.change(|options| *options = saved, cx);
    }

    fn change(&mut self, change: impl FnOnce(&mut ActionsOnSave), cx: &mut Context<Self>) {
        change(&mut self.shown.options);
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn cell(page: &WeakEntity<Self>, action: Action, column: usize, state: &CellState, window: &mut Window, cx: &mut App) -> AnyElement {
        let width = state.width - 2. * SIDE_INSET;
        let rows = Self::cell_rows(page, action, column, state.hovered, width, window, cx);
        let (content, _, _) = layout(rows, Some(width), window, cx);
        div().pl(px(SIDE_INSET)).child(content).into_any_element()
    }

    /// The width that a double click on the column's edge fits it to.
    fn cell_width(page: &WeakEntity<Self>, action: Action, column: usize, window: &mut Window, cx: &mut App) -> f32 {
        let rows = Self::cell_rows(page, action, column, false, 0., window, cx);
        layout(rows, None, window, cx).1 + 2. * SIDE_INSET
    }

    fn cell_rows(
        page: &WeakEntity<Self>,
        action: Action,
        column: usize,
        hovered: bool,
        width: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Row> {
        let Some(shown) = page.upgrade().map(|page| page.read(cx).shown.clone()) else { return Vec::new() };
        if column == 0 {
            return action_rows(page, &shown, action, hovered, width, window, cx);
        }
        let color = cx.theme().color_or("Label.disabledForeground", 0x6F737A);
        let label = Cell::label_colored(message(IDE, "actions.on.save.label.activated.on.any.save", cx), color, window, cx);
        vec![Row::new(vec![label])]
    }

    /// The height of the highest row (`calculateRowHeight`).
    fn row_height(page: &WeakEntity<Self>, shown: &Shown, window: &mut Window, cx: &mut App) -> f32 {
        let heights = ACTIONS.map(|action| {
            let rows = action_rows(page, shown, action, false, 0., window, cx);
            layout(rows, None, window, cx).2
        });
        heights.into_iter().fold(Table::row_height(cx), f32::max)
    }

    /// `ActivatedOnColumnInfo.getMaxStringValue` in the table's font, and `Table.cellNoFocusBorder`'s sides
    /// (`TableView.updateColumnSizes`). That is done as the table is made, when it has no width yet to spread over its
    /// columns, and still has the vertical lines that `setShowGrid` takes away.
    fn second_column_width(window: &Window, cx: &mut App) -> f32 {
        let shortcut = ActionShortcuts::text("SaveAll", cx).filter(|text| !text.is_empty());
        let widest = match shortcut {
            Some(shortcut) => {
                message(IDE, "actions.on.save.label.activated.on.explicit.save.with.0.shortcut", cx).replace("{0}", &shortcut)
            }
            None => message(IDE, "actions.on.save.label.activated.on.explicit.save", cx).to_string(),
        };
        let theme = cx.theme();
        let border = theme.insets("Table.cellNoFocusBorder", jolt_ui::Insets::new(2, 3, 2, 3));
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let text = java_string_width(&(widest + "xxxxxx"), &font, theme.ui_font_size, window);
        f32::from(text + border.left + border.right) + VERTICAL_LINES
    }

    /// `createFileTypesPopup`.
    fn choose_types(&mut self, action: TypedAction, link: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let types = self.root.as_deref().map(|root| ApplicableTypes::of(root, action, cx)).unwrap_or_default();
        let run = run_of(&self.shown.options, action).clone();
        let children = types.iter().map(|choice| TreeNode::leaf(Node::Type(choice.name))).collect();
        let all = message(CODE_INSIGHT, "actions.on.save.page.label.all.file.types", cx);
        let policy = CheckPolicy::DEFAULT;
        let shown = Rc::new(types.clone());
        let icons = shown.clone();
        let tree = cx.new(|cx| {
            let choice = |types: &[FileTypeChoice], name: &str| types.iter().find(|choice| choice.name == name).cloned();
            let text = move |node: &Node| match node {
                Node::All => all.clone(),
                Node::Type(name) => choice(&shown, name).map(|choice| choice.text).unwrap_or_default(),
            };
            let icon = move |node: &Node| match node {
                Node::All => None,
                Node::Type(name) => choice(&icons, name).map(|choice| choice.icon),
            };
            let mut tree = CheckboxTree::new(vec![TreeNode::branch(Node::All, children)], policy, text, cx).with_icons(icon);
            tree.set_checked(Node::All, run.all_types, cx);
            for choice in &types {
                tree.set_checked(Node::Type(choice.name), run.is_for(choice.name), cx);
            }
            tree.tree().update(cx, |rows, cx| {
                rows.expand_all_of([Node::All], cx);
                rows.select(Some(Node::All), cx);
            });
            tree
        });
        let content = tree.read(cx).pane_size(window, cx).map(|side| side + 2.);
        let origin = window.bounds().origin + DropDownLink::popup_point(link);
        let popup = CheckboxTreePopup::open(tree.clone(), origin, content, None, window, cx);
        // `onFileTypePopupClosed`.
        cx.subscribe(&popup, move |this, popup, _: &PopupClosed, cx| {
            if this.types_popup.as_ref() == Some(&popup) {
                this.types_popup = None;
            }
            let tree = tree.read(cx);
            let chosen = types.iter().filter(|choice| tree.is_checked(&Node::Type(choice.name))).map(|choice| choice.name.to_owned());
            let chosen = (!tree.is_checked(&Node::All)).then(|| chosen.collect());
            this.change(|options| run_of_mut(options, action).choose(chosen), cx);
        })
        .detach();
        self.types_popup = Some(popup);
    }

    /// `createChangedLinesDropDownLink`'s list.
    fn choose_lines(&mut self, link: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (at, style) = DropDownLink::list_place(link, cx);
        let entries = [(WHOLE_FILE, "whole.file"), (CHANGED_LINES, "changed.lines")];
        let entries = entries
            .map(|(id, key)| ListEntry::Item(ListItem::new(id, message(CODE_INSIGHT, &format!("actions.on.save.page.label.{key}"), cx))));
        let choose = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            this.change(|options| options.only_changed_lines = id == CHANGED_LINES, cx);
        };
        ContextMenu::show_list_styled(self, |this| &mut this.menu, entries.into(), at, style, choose, window, cx);
    }
}

/// `createActionNamePanel`: the check box with its comment, and the links after it; `width` is what there is for them.
fn action_rows(
    page: &WeakEntity<ActionsOnSavePage>,
    shown: &Shown,
    action: Action,
    hovered: bool,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Row> {
    let options = &shown.options;
    let mut links = Vec::new();
    if let Some((key, id)) = action.link().filter(|_| hovered) {
        let page = page.clone();
        let go = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            page.update(cx, |_, cx| cx.emit(GoToPage(id))).ok();
        };
        let link = Cell::link(("configure", action as usize), message(CODE_INSIGHT, key, cx), go, window, cx);
        links.push(if super::is_ported(id) { link } else { link.unported() });
    }
    if let Some(typed) = action.typed() {
        let page = page.clone();
        let choose = move |link: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| page.choose_types(typed, link, window, cx)).ok();
        };
        let text = types_text(run_of(options, typed), shown.types(typed), cx);
        links.push(Cell::drop_down_link(("file-types", action as usize), text, choose, window, cx));
    }
    if action == Action::Format && shown.has_vcs {
        let page = page.clone();
        let choose = move |link: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| page.choose_lines(link, window, cx)).ok();
        };
        let key = if options.only_changed_lines { "changed.lines" } else { "whole.file" };
        let text = message(CODE_INSIGHT, &format!("actions.on.save.page.label.{key}"), cx);
        links.push(Cell::drop_down_link("changed-lines", text, choose, window, cx));
    }

    // The check box has no least size: what the links leave cuts off its text.
    let name = action.name(cx);
    let room = width - links.iter().map(|link| DEFAULT_GAP + link.width).sum::<f32>() + checkbox::INSETS.1;
    let theme = cx.theme();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_room = room - checkbox::ICON_SIZE - checkbox::TEXT_GAP;
    let text: SharedString =
        if width > 0. { clip_string(&name, text_room, &font, theme.ui_font_size, window).into() } else { name.clone() };
    let is_on = action.typed().map_or(options.clean_up, |typed| run_of(options, typed).is_on);
    let page = page.clone();
    let toggle = move |is_on: bool, _: &mut Window, cx: &mut App| {
        let set = |options: &mut ActionsOnSave| match action.typed() {
            Some(typed) => run_of_mut(options, typed).is_on = is_on,
            None => options.clean_up = is_on,
        };
        page.update(cx, |page, cx| page.change(set, cx)).ok();
    };
    let box_width = CheckBox::width(&text, window, cx);
    let check_box = CheckBox::new(("action-on-save", action as usize), text, is_on).on_toggle(toggle);
    let check_box = Cell::checkbox(check_box, box_width).searchable(name).resizable();
    let mut rows = vec![Row::new([check_box].into_iter().chain(links).collect())];
    match action.typed().map(|typed| run_of(options, typed)) {
        None => rows.push(Row::comment(message(CODE_INSIGHT, "actions.on.save.page.code.cleanup.comment", cx), true)),
        // `getComment`.
        Some(run) if run.is_on && !run.all_types && run.types.is_empty() => {
            let text = message(CODE_INSIGHT, "actions.on.save.page.warning.no.file.types.selected", cx);
            rows.push(Row::comment(text, true).comment_icon(WARNING));
        }
        Some(_) => {}
    }
    rows
}

impl Render for ActionsOnSavePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.has_row_height {
            self.has_row_height = true;
            let height = Self::row_height(&cx.weak_entity(), &self.shown, window, cx);
            let second = Self::second_column_width(window, cx);
            let names = ["actions.on.save.table.column.name.action", "actions.on.save.table.column.name.activated.on"];
            let [first, last] = names.map(|name| message(IDE, name, cx));
            self.table.update(cx, |table, cx| {
                table.set_look(TableLook { selectable: false, reorderable: false, row_height: Some(height), ..Default::default() });
                table.set_columns(vec![TableColumn::new(first, COLUMN_WIDTH), TableColumn::new(last, second).limits(15., second)], cx);
            });
        }
        let border = cx.theme().color_or("Borders.color", 0x2B2D30);
        let go = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(GoToPage(super::general::ID)));
        let link = Cell::link("autosave", message(IDE, "actions.on.save.link.configure.autosave.options", cx), go, window, cx);
        div()
            .id("actions-on-save")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(div().size_full().p(px(1.)).child(self.table.clone()))
                    .children(RectOutline::new(window.scale_factor()).elements(border)),
            )
            .child(div().flex_none().mt(px(LINK_GAP)).h(px(link.height)).child(link.element))
            .children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_link_says_which_types_are_chosen(cx: &mut gpui::TestAppContext) {
        let types = [FileTypeChoice { name: "Go", text: "Go files".into(), icon: "".into() }];
        let mut run = RunOnSave::default();
        cx.update(|cx| {
            let mut text = |names: Option<&[&str]>| {
                run.choose(names.map(|names| names.iter().map(|name| (*name).to_owned()).collect()));
                types_text(&run, &types, cx).to_string()
            };
            assert_eq!(text(None), "All file types");
            assert_eq!(text(Some(&[])), "Select file types");
            assert_eq!(text(Some(&["Go"])), "Files: Go files");
            assert_eq!(text(Some(&["Rust", "Go", "JSON"])), "Files: Go files, 2 more");
        });
    }
}
