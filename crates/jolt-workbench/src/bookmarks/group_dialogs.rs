// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/GroupInputDialog.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/GroupInputValidator.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/GroupCreateDialog.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/GroupRenameDialog.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/GroupSelectDialog.kt

//! The dialogs that ask for a list of bookmarks: a new one, one to rename, or one among those there are.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, px,
};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form::{BorderedField, field_height, field_width};
use jolt_ui::form_layout::Cell;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::text_field::TextField;
use jolt_ui::validation_popup::ValidationTooltip;

use super::manager::{BUNDLE, BookmarksManager};
use super::model::GroupId;
use crate::main_menu::message;

/// The panel's `VerticalLayout` and the last row's `HorizontalLayout`.
const ROW_GAP: f32 = 5.;
const HELP_GAP: f32 = 10.;
/// `JTextField(30)`.
const COLUMNS: usize = 30;
/// `AllIcons.General.ContextHelp`.
const HELP_ICON: f32 = 16.;

/// What a dialog asks for.
#[derive(Clone)]
pub(super) enum Asked {
    /// `GroupCreateDialog`.
    Create,
    /// `GroupSelectDialog`, among these lists.
    Select(Vec<GroupId>),
    /// `GroupRenameDialog`.
    #[allow(dead_code)]
    Rename(GroupId),
}

enum Component {
    Field(Entity<TextField>),
    Combo(Entity<ComboBox>),
}

struct GroupDialog {
    manager: Entity<BookmarksManager>,
    component: Component,
    /// The lists whose names are no error (`GroupInputValidator.groups`).
    allowed: Vec<GroupId>,
    is_default: bool,
    /// Whether it was to close with a wrong name. `initValidation` looks at the name only as the dialog opens and then, as
    /// `continuousValidation` is off with a `DialogPanel`, when the button is pressed: it stays disabled after that.
    refused: bool,
    tooltip: ValidationTooltip,
}

/// `GroupInputValidator.getErrorText`: an empty text is wrong too, without a word.
fn error(manager: &Entity<BookmarksManager>, allowed: &[GroupId], name: &str, cx: &App) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some(String::new());
    }
    let taken = manager.read(cx).bookmarks().group_named(name).is_some_and(|group| !allowed.contains(&group));
    taken.then(|| message(BUNDLE, "dialog.name.exists.error", &[], cx))
}

/// `GroupInputValidator.findValidName`.
fn valid_name(manager: &Entity<BookmarksManager>, cx: &App) -> String {
    let initial = message(BUNDLE, "dialog.group.new.group.name", &[], cx);
    let mut names = std::iter::once(initial.clone()).chain((1..=99).map(|index| format!("{initial} ({index})")));
    names.find(|name| error(manager, &[], name, cx).is_none()).unwrap_or(initial)
}

impl GroupDialog {
    fn name(&self, cx: &App) -> String {
        match &self.component {
            Component::Field(field) => field.read(cx).text().trim().to_owned(),
            Component::Combo(combo) => combo.read(cx).item(cx).trim().to_owned(),
        }
    }

    fn error(&self, cx: &App) -> Option<String> {
        error(&self.manager, &self.allowed, &self.name(cx), cx)
    }

    /// The check box and the help icon beside it.
    fn default_row(&self, window: &mut Window, cx: &mut Context<Self>) -> (gpui::Div, f32) {
        let this = cx.weak_entity();
        let text = message(BUNDLE, "dialog.group.checkbox.label", &[], cx);
        let width = CheckBox::width(&text, window, cx);
        let check = CheckBox::new("bookmark-list-default", text, self.is_default).on_toggle(move |checked, _, cx| {
            let set = |this: &mut Self, cx: &mut Context<Self>| {
                this.is_default = checked;
                cx.notify();
            };
            this.update(cx, set).ok();
        });
        let height = jolt_ui::checkbox::HEIGHT;
        let tooltip = SharedString::from(message(BUNDLE, "dialog.group.help.tooltip", &[], cx));
        let tooltip = HelpTooltip::by_place(move |_| Some(tooltip.clone()));
        let id = "bookmark-list-help";
        let icon = div().absolute().top(px(((height - HELP_ICON) / 2.).floor())).child(jolt_ui::form::context_help());
        let help = div().id(id).relative().w(px(HELP_ICON)).h(px(height)).child(icon);
        let row = div().flex().gap(px(HELP_GAP)).h(px(height)).child(check).child(tooltip.install_on(help, id, window, cx));
        (row, width + HELP_GAP + HELP_ICON)
    }

    fn size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let label = Cell::label(message(BUNDLE, "dialog.group.message.label", &[], cx), window, cx);
        let check = CheckBox::width(&message(BUNDLE, "dialog.group.checkbox.label", &[], cx), window, cx) + HELP_GAP + HELP_ICON;
        let (width, height) = match &self.component {
            Component::Field(_) => (field_width(COLUMNS, window, cx), field_height(cx)),
            Component::Combo(combo) => (combo.read(cx).preferred_width(window, cx), jolt_ui::combo_box::height(cx)),
        };
        let height = label.height + ROW_GAP + height + ROW_GAP + jolt_ui::checkbox::HEIGHT;
        gpui::size(label.width.max(width).max(check), height)
    }
}

impl Render for GroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = Cell::label(message(BUNDLE, "dialog.group.message.label", &[], cx), window, cx);
        let error = self.error(cx);
        let shown = error.clone().filter(|error| !error.is_empty()).map(|error| (error, false));
        let (focus, text) = match &self.component {
            Component::Field(field) => (field.focus_handle(cx), field.read(cx).text().to_owned()),
            Component::Combo(combo) => (combo.focus_handle(cx), self.name(cx)),
        };
        let tooltip = self.tooltip.over(shown, focus, &text, 0.);
        let component = match &self.component {
            Component::Field(field) => {
                let outline = error.is_some().then_some(jolt_ui::form::Outline::Error);
                let field = field.clone();
                let sized = move |bounds: gpui::Bounds<gpui::Pixels>, _: &mut Window, _: &mut App| {
                    BorderedField::new(field.clone(), f32::from(bounds.size.width)).outline(outline)
                };
                div().h(px(field_height(cx))).child(jolt_ui::size_aware::with_allocation(sized))
            }
            Component::Combo(combo) => {
                let is_wrong = error.is_some();
                combo.update(cx, |combo, cx| combo.set_error(is_wrong, cx));
                let combo = combo.clone();
                let sized = move |bounds: gpui::Bounds<gpui::Pixels>, _: &mut Window, cx: &mut App| {
                    combo.update(cx, |combo, _| combo.lay_out(f32::from(bounds.size.width)));
                    combo.clone()
                };
                div().h(px(jolt_ui::combo_box::height(cx))).child(jolt_ui::size_aware::with_allocation(sized))
            }
        };
        let (default_row, _) = self.default_row(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .child(div().h(px(label.height)).child(label.element))
            .child(component.relative().w_full().child(div().absolute().top_0().left_0().size_full().child(tooltip)))
            .child(default_row)
    }
}

/// Asks for a list; `then` gets it, made or renamed as asked for. `adding` is whether a bookmark is to go to it.
pub(super) fn show(
    manager: &Entity<BookmarksManager>,
    asked: Asked,
    adding: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(GroupId, &mut App) + 'static,
) {
    let model = manager.read(cx).bookmarks();
    let name_of = |group: &GroupId| model.group(*group).map(|group| group.name.clone()).unwrap_or_default();
    let mut is_default = false;
    let (title, ok, names, name) = match &asked {
        Asked::Create if adding => ("dialog.bookmark.add.title", "dialog.bookmark.add.button", None, valid_name(manager, cx)),
        Asked::Create => ("dialog.group.create.title", "dialog.group.create.button", None, valid_name(manager, cx)),
        Asked::Select(groups) => {
            let names: Vec<String> = groups.iter().map(name_of).collect();
            let first = names.first().cloned().unwrap_or_default();
            match adding {
                true => ("dialog.bookmark.add.title", "dialog.bookmark.add.button", Some(names), first),
                false => ("dialog.group.select.title", "dialog.group.select.button", Some(names), first),
            }
        }
        Asked::Rename(group) => {
            is_default = model.default_group() == Some(*group);
            ("dialog.group.rename.title", "dialog.group.rename.button", None, name_of(group))
        }
    };
    let allowed = match &asked {
        Asked::Create => Vec::new(),
        Asked::Select(groups) => groups.clone(),
        Asked::Rename(group) => vec![*group],
    };
    let dialog = cx.new(|cx| {
        let component = match names {
            Some(names) => {
                let combo = cx.new(|cx| ComboBox::editable(names.into_iter().map(SharedString::from).collect(), &name, cx));
                combo.update(cx, |combo, _| combo.set_editor_columns(COLUMNS));
                cx.observe(&combo, |_, _, cx| cx.notify()).detach();
                Component::Combo(combo)
            }
            None => {
                let field = cx.new(TextField::new);
                field.update(cx, |field, cx| field.set_text(&name, cx));
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                Component::Field(field)
            }
        };
        // The popup goes with the dialog.
        cx.on_release(|this: &mut GroupDialog, cx| this.tooltip.close(cx)).detach();
        GroupDialog { manager: manager.clone(), component, allowed, is_default, refused: false, tooltip: ValidationTooltip::default() }
    });
    let mut button = DialogButton::default(message(BUNDLE, ok, &[], cx)).enabled_when({
        let dialog = dialog.clone();
        move |cx| !dialog.read(cx).refused
    });
    if matches!(asked, Asked::Select(_)) && !adding {
        // A name no list has makes one.
        let dialog = dialog.clone();
        button = button.label_when(move |cx| {
            let dialog = dialog.read(cx);
            let is_new = dialog.manager.read(cx).bookmarks().group_named(&dialog.name(cx)).is_none();
            message(BUNDLE, if is_new { "dialog.group.create.button" } else { "dialog.group.select.button" }, &[], cx).into()
        });
    }
    let focus = match &dialog.read(cx).component {
        Component::Field(field) => field.focus_handle(cx),
        Component::Combo(combo) => combo.focus_handle(cx),
    };
    let check = dialog.clone();
    let check = move |result, _: &mut Window, cx: &mut App| {
        let refused = result == DialogResult::Button(1) && check.read(cx).error(cx).is_some();
        if refused {
            check.update(cx, |dialog, cx| {
                dialog.refused = true;
                cx.notify();
            });
        }
        !refused
    };
    let options = DialogOptions {
        buttons: vec![DialogButton::new("Cancel"), button],
        focus: Some(focus),
        before_close: Some(Rc::new(check)),
        ..DialogOptions::new(message(BUNDLE, title, &[], cx), dialog.clone(), dialog.read(cx).size(window, cx))
    };
    let manager = manager.clone();
    let close = move |result, cx: &mut App| {
        if result != DialogResult::Button(1) {
            return;
        }
        let (name, is_default) = (dialog.read(cx).name(cx), dialog.read(cx).is_default);
        let group = manager.update(cx, |manager, cx| {
            manager.change(cx, |model| match asked {
                Asked::Create => model.add_group(&name, is_default),
                Asked::Select(_) => match model.group_named(&name) {
                    Some(group) => {
                        model.set_default(group, is_default);
                        Some(group)
                    }
                    None => model.add_group(&name, is_default),
                },
                Asked::Rename(group) => {
                    model.rename_group(group, &name);
                    model.set_default(group, is_default);
                    Some(group)
                }
            })
        });
        if let Some(group) = group {
            then(group, cx);
        }
    };
    DialogWrapper::open(options, window, close, cx);
}
