// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/newItemPopup/NewItemPopupUtil.java
// - platform/platform-impl/src/com/intellij/ide/ui/newItemPopup/NewItemSimplePopupPanel.java
// - platform/platform-impl/src/com/intellij/ide/ui/newItemPopup/NewItemWithTemplatesPopupPanel.java
// - platform/lang-impl/src/com/intellij/ide/actions/newclass/CreateWithTemplatesDialogPanel.java
// - platform/lang-impl/src/com/intellij/ide/actions/newclass/TemplateListCellRenderer.kt
// - platform/lang-impl/src/com/intellij/ide/actions/CreateFileFromTemplateDialog.java (NonBlockingPopupBuilderImpl)
// - platform/lang-impl/src/com/intellij/ide/actions/CreateDirectoryOrPackagePopup.java
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java (the hint)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextBorder.java (the error outline)

//! The popup that asks for a new item's name (`NewItemPopupUtil.createNewItemPopup` with
//! `NewItemSimplePopupPanel`): a title, a borderless field with "Name" in it until something is
//! typed, in a window of its own centered in its owner. Enter checks the name and applies it, or shows why not; Escape
//! or a click outside cancels.
//!
//! Below the field there can be a list, which Up and Down move about in while the field keeps the focus: of the kinds that the
//! new item can be of ([`InputPopup::with_kinds`]), or of names to take ([`InputPopup::with_suggestions`]), those that match
//! what is typed.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, px,
};

use crate::colored_text::{ColoredCell, Fragment};
use crate::current_theme::popup;
use crate::field_extensions::{self, Extension};
use crate::jb_list::{JbList, ListSelectionChanged, RowDoubleClicked};
use crate::lcr_row::LcrRow;
use crate::name_matcher::{self, MinusculeMatcher};
use crate::text_field::{TextField, TextFieldEvent};
use crate::text_metrics::java_string_width;
use crate::title_panel::TitlePanel;
use crate::validation_popup::ValidationTooltip;
use crate::{ActiveTheme, PerformAction};

/// The field's height in the New UI, its columns (`setColumns(30)`) and its left inset.
const FIELD_HEIGHT: f32 = 32.;
const COLUMNS: f32 = 30.;
const FIELD_INSET: f32 = 13.;
/// Darcula's margin for text fields, after the left inset.
const MARGIN: f32 = 6.;
/// `Popup.Body.bottomInsetNoAd`.
const BOTTOM_INSET: f32 = 8.;
/// The line above the list, and the list's own room above its rows; below them it has `BOTTOM_INSET`.
const LINE: f32 = 1.;
const LIST_TOP: f32 = 4.;
/// `UIUtil.getListCellHPadding`: a `ColoredListCellRenderer`'s ipad at the sides.
const CELL_PADDING: f32 = 7.;
/// Darcula's text border insets (its `BW` and `LW`), which `ErrorBorder` adds while there is an
/// error, and the outline it paints then: 2 pixels wide, 2 pixels in, rounded by `Component.arc`.
const ERROR_INSET: f32 = 3.;
const OUTLINE_INSET: f32 = 2.;
const OUTLINE_WIDTH: f32 = 2.;
const OUTLINE_RADIUS: f32 = 4.;
pub enum InputPopupEvent {
    Applied(String),
    Dismissed,
}

/// What a validator says about a name (`InputValidatorEx.getErrorText`, `getWarningText`).
#[derive(Clone)]
pub enum InputMessage {
    /// The name cannot be applied.
    Error(SharedString),
    /// The name can be applied, but probably should not be.
    Warning(SharedString),
}

type Validator = Box<dyn Fn(&str, &App) -> Option<InputMessage>>;
type KindMatcher = Box<dyn Fn(&str, &ItemKind) -> bool>;

/// A kind that a new item can be of (`CreateWithTemplatesDialogPanel.TemplatePresentation`).
#[derive(Clone)]
pub struct ItemKind {
    id: SharedString,
    name: SharedString,
    icon: Option<SharedString>,
    usual_name: Option<SharedString>,
    validate: Option<Rc<dyn Fn(&str) -> Option<InputMessage>>>,
}

impl ItemKind {
    pub fn new(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self { id: id.into(), name: name.into(), icon: None, usual_name: None, validate: None }
    }

    /// Shown in the list, and in the field while the kind is chosen.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// What an item of this kind is usually called (`targetName`), which choosing the kind puts in the field unless something
    /// else is typed there.
    pub fn usual_name(mut self, name: impl Into<SharedString>) -> Self {
        self.usual_name = Some(name.into());
        self
    }

    /// Checks names of this kind, after the popup's own check.
    pub fn validate(mut self, validate: impl Fn(&str) -> Option<InputMessage> + 'static) -> Self {
        self.validate = Some(Rc::new(validate));
        self
    }
}

/// A name to take (`CreateDirectoryOrPackageAction.CompletionItem`).
#[derive(Clone)]
pub struct Suggestion {
    pub name: SharedString,
    pub icon: Option<SharedString>,
    /// Where it is from, which stands above those from there. They belong next to each other.
    pub source: SharedString,
}

/// The suggestions in the list, and what they were found by.
#[derive(Default)]
struct Found {
    items: Vec<Suggestion>,
    matcher: Option<MinusculeMatcher>,
}

/// What the list below the field is of.
enum Choices {
    Kinds { kinds: Vec<ItemKind>, matcher: Option<KindMatcher>, is_chosen_by_user: bool },
    Suggestions { all: Vec<Suggestion>, found: Rc<RefCell<Found>> },
}

pub struct InputPopup {
    title: SharedString,
    field: Entity<TextField>,
    /// What is wrong with the name (`setError`, `setWarning`).
    message: Option<InputMessage>,
    /// The message's popup, over the field.
    hint: std::rc::Rc<ValidationTooltip>,
    /// The message follows the name as it is typed, rather than showing on Enter and going once
    /// the name changes.
    live: bool,
    validate: Validator,
    choices: Option<(Entity<JbList>, Choices)>,
    /// The text that choosing something from the list has put in the field, and the row that a name's match has chosen, until
    /// the popup is told of the change.
    set_text: Option<String>,
    matched_row: Option<usize>,
    /// The width it opened with, and the size its window has.
    width: Option<f32>,
    window_size: Option<gpui::Size<f32>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<InputPopupEvent> for InputPopup {}

impl Focusable for InputPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl InputPopup {
    /// A popup titled `title` whose name `validate` checks, on Enter or, if `live`, as it is typed.
    pub fn new(
        title: impl Into<SharedString>,
        live: bool,
        validate: impl Fn(&str, &App) -> Option<InputMessage> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_empty_text("Name");
            field
        });
        // `DocumentAdapter.textChanged`.
        let subscription = cx.subscribe(&field, |this, field, _: &TextFieldEvent, cx| {
            let text = field.read(cx).text().to_owned();
            this.message = if this.live { (this.validate)(&text, cx) } else { None };
            if this.set_text.take().as_ref() != Some(&text) {
                this.follow_text(&text, cx);
            }
            cx.notify();
        });
        Self {
            title: title.into(),
            field,
            message: None,
            hint: std::rc::Rc::new(ValidationTooltip::at_left()),
            live,
            validate: Box::new(validate),
            choices: None,
            set_text: None,
            matched_row: None,
            width: None,
            window_size: None,
            _subscriptions: vec![subscription],
        }
    }

    /// The name that it opens with, all of it selected where there are kinds (`setDefaultText`).
    pub fn initial_value(&self, value: &str, cx: &mut App) {
        let has_kinds = matches!(self.choices, Some((_, Choices::Kinds { .. })));
        self.field.update(cx, |field, cx| {
            field.set_text(value, cx);
            if !has_kinds {
                field.move_to_end(cx);
            }
        });
    }

    /// Asks what kind of item it is to be, `chosen` or else the first. There is a list only of several kinds.
    pub fn with_kinds(mut self, kinds: Vec<ItemKind>, chosen: Option<&str>, cx: &mut Context<Self>) -> Self {
        let first = chosen.and_then(|id| kinds.iter().position(|kind| kind.id == id)).unwrap_or(0);
        let shown = kinds.clone();
        let list = cx.new(|cx| {
            let row = move |index: usize, state, cx: &App| {
                let (row, kind) = (LcrRow::new(state, cx), &shown[index]);
                match &kind.icon {
                    Some(icon) => row.icon(icon.clone()),
                    None => row,
                }
                .text(kind.name.clone())
            };
            Self::below_field(LcrRow::list(kinds.len(), row, cx).with_background(popup::background))
        });
        self.add_list(list.clone(), Choices::Kinds { kinds, matcher: None, is_chosen_by_user: false }, cx);
        self.matched_row = Some(first);
        list.update(cx, |list, cx| list.select(Some(first), cx));
        self
    }

    /// Chooses the first kind that `matches` the name typed, until the user has chosen one (`setKindSelector`).
    pub fn with_kinds_by_name(mut self, matches: impl Fn(&str, &ItemKind) -> bool + 'static) -> Self {
        if let Some((_, Choices::Kinds { matcher, .. })) = &mut self.choices {
            *matcher = Some(Box::new(matches));
        }
        self
    }

    /// Offers names, of which several can be taken.
    pub fn with_suggestions(mut self, all: Vec<Suggestion>, cx: &mut Context<Self>) -> Self {
        let found = Rc::new(RefCell::new(Found { items: all.clone(), matcher: None }));
        let list = cx.new(|cx| {
            let height = crate::current_theme::list::row_height(cx.theme()).into();
            let cell = |found: &Found, index: usize, is_selected: bool, cx: &App| {
                let theme = cx.theme();
                let Suggestion { name, icon, .. } = &found.items[index];
                let color = if is_selected {
                    crate::jb_list::list_selection_foreground(theme)
                } else {
                    theme.color_or("List.foreground", 0xBCBEC4)
                };
                let cell = ColoredCell::new(crate::current_theme::list::row_height(theme).into()).ipad(CELL_PADDING, CELL_PADDING);
                let cell = icon.iter().fold(cell, |cell, icon| cell.icon(icon.clone()));
                let ranges = found.matcher.as_ref().and_then(|matcher| matcher.matching_fragments(name));
                let ranges = name_matcher::byte_ranges(name, &ranges.unwrap_or_default());
                cell.append(Fragment::new(name.clone(), color)).highlight_matches(1, &ranges)
            };
            let (drawn, measured, named, said) = (found.clone(), found.clone(), found.clone(), found.clone());
            let draw = move |row: &crate::jb_list::ListRow, _: &mut Window, cx: &mut App| -> crate::tree::CellPainter {
                let cell = cell(&drawn.borrow(), row.item, row.is_selected, cx);
                Rc::new(move |_, _| cell.clone().into_any_element())
            };
            let mut list = JbList::new(all.len(), height, draw, cx).with_multiple_selection();
            list.set_cell_width(move |row, window, cx| cell(&measured.borrow(), row.item, false, cx).preferred_width(window, cx));
            let list = list.with_captions(move |item| named.borrow().items[item].source.clone());
            Self::below_field(list.with_text(move |item| said.borrow().items[item].name.to_string()))
        });
        self.add_list(list, Choices::Suggestions { all, found }, cx);
        self
    }

    fn below_field(list: JbList) -> JbList {
        let insets = gpui::Edges { top: px(LIST_TOP), bottom: px(BOTTOM_INSET), ..Default::default() };
        list.without_border().with_insets(insets).following_a_field()
    }

    fn add_list(&mut self, list: Entity<JbList>, choices: Choices, cx: &mut Context<Self>) {
        self._subscriptions.push(cx.subscribe(&list, |this, _, change: &ListSelectionChanged, cx| this.follow_list(change.0, cx)));
        self._subscriptions.push(cx.subscribe(&list, |this, _, _: &RowDoubleClicked, cx| this.apply(cx)));
        let (field, keys) = (self.field.focus_handle(cx), list.downgrade());
        self._subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            let is_taken = field.is_focused(window) && keys.update(cx, |list, cx| list.field_key(&event.keystroke, cx)).unwrap_or(false);
            if is_taken {
                cx.stop_propagation();
            }
        }));
        self.choices = Some((list, choices));
    }

    /// The kind that is chosen.
    pub fn kind(&self, cx: &App) -> Option<SharedString> {
        self.chosen_kind(cx).map(|kind| kind.id.clone())
    }

    fn chosen_kind(&self, cx: &App) -> Option<&ItemKind> {
        let Some((list, Choices::Kinds { kinds, .. })) = &self.choices else { return None };
        kinds.get(list.read(cx).selected()?)
    }

    /// The suggestions that are chosen, whose names the new items get rather than the one in the field.
    pub fn suggestions(&self, cx: &App) -> Vec<SharedString> {
        let Some((list, Choices::Suggestions { found, .. })) = &self.choices else { return Vec::new() };
        let found = found.borrow();
        list.read(cx).selected_items().into_iter().map(|item| found.items[item].name.clone()).collect()
    }

    /// The list's selection has changed.
    fn follow_list(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let Some((_, choices)) = &mut self.choices else { return };
        let text = self.field.read(cx).text().to_owned();
        let new = match choices {
            Choices::Kinds { kinds, is_chosen_by_user, .. } => {
                let is_matched = row.is_some() && self.matched_row.take() == row;
                *is_chosen_by_user |= !is_matched;
                let name = text.trim();
                let is_own = !name.is_empty() && !kinds.iter().any(|kind| kind.usual_name.as_deref() == Some(name));
                row.filter(|_| !is_own).map(|row| kinds[row].usual_name.clone().unwrap_or_default())
            }
            Choices::Suggestions { found, .. } => row.map(|row| found.borrow().items[row].name.clone()),
        };
        if let Some(new) = new.filter(|new| *new != text) {
            self.set_text = Some(new.to_string());
            self.field.update(cx, |field, cx| {
                field.set_text(&new, cx);
                field.move_to_end(cx);
            });
        }
        cx.notify();
    }

    /// The field's text has changed, other than by the list.
    fn follow_text(&mut self, text: &str, cx: &mut Context<Self>) {
        match &mut self.choices {
            Some((list, Choices::Kinds { kinds, matcher: Some(matches), is_chosen_by_user: false })) => {
                let row = kinds.iter().position(|kind| matches(text.trim(), kind));
                if row.is_some() && row != list.read(cx).selected() {
                    self.matched_row = row;
                    list.update(cx, |list, cx| {
                        list.select(row, cx);
                        list.ensure_visible(row.unwrap_or(0), cx);
                    });
                }
            }
            Some((list, Choices::Suggestions { all, found })) => {
                let matcher = MinusculeMatcher::new(&format!("*{text}"), name_matcher::MatchingMode::IgnoreCase, "");
                let items: Vec<_> = all.iter().filter(|item| matcher.matches(&item.name)).cloned().collect();
                let count = items.len();
                *found.borrow_mut() = Found { items, matcher: Some(matcher) };
                list.update(cx, |list, cx| list.set_rows(count, cx));
            }
            _ => {}
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        let (names, name) = match &self.choices {
            Some((_, Choices::Suggestions { .. })) => (self.suggestions(cx), text),
            Some((_, Choices::Kinds { .. })) => (Vec::new(), text.trim().to_owned()),
            None => (Vec::new(), text),
        };
        // The validators refuse an empty name with nothing to say about it.
        if name.is_empty() && names.is_empty() {
            return;
        }
        let own = self.chosen_kind(cx).and_then(|kind| kind.validate.clone());
        let checked = |name: &str| match (self.validate)(name, cx) {
            Some(InputMessage::Error(error)) => Some(error),
            _ => match own.as_ref().and_then(|validate| validate(name)) {
                Some(InputMessage::Error(error)) => Some(error),
                _ => None,
            },
        };
        let error = if names.is_empty() { checked(&name) } else { names.iter().find_map(|name| checked(name)) };
        match error {
            Some(error) => {
                self.message = Some(InputMessage::Error(error));
                cx.notify();
            }
            None => cx.emit(InputPopupEvent::Applied(name)),
        }
    }

    fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => self.apply(cx),
            "EditorEscape" => cx.emit(InputPopupEvent::Dismissed),
            _ => cx.propagate(),
        }
    }

    /// The popup's size: the header, and the field 30 columns of "m" wide after its inset, or as wide as the list would like to
    /// be. It keeps the width that it opens with (`pack(false, true)`).
    fn size(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Size<f32> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let column = f32::from(java_string_width("m", &font, theme.ui_font_size, window));
        let title = TitlePanel::new(self.title.clone(), true).preferred_width(window, cx);
        let list = self.list_size(window, cx);
        let width = *self.width.get_or_insert((FIELD_INSET + COLUMNS * column).max(title).max(list.map_or(0., |(width, _)| width)));
        let below = list.map_or(BOTTOM_INSET, |(_, height)| LINE + height);
        gpui::size(width, TitlePanel::height(cx) + FIELD_HEIGHT + below)
    }

    /// The size that the list would like to have, if it shows (`setTemplatesListVisible`).
    fn list_size(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<(f32, f32)> {
        let (list, choices) = self.choices.as_ref()?;
        let least = if matches!(choices, Choices::Kinds { .. }) { 1 } else { 0 };
        if list.read(cx).row_count() <= least {
            return None;
        }
        Some(list.update(cx, |list, cx| {
            let widest = list.widest_row(window, cx);
            list.preferred_viewport_size(widest, cx)
        }))
    }

    /// The chosen kind's icon, before the text (`TemplateIconExtension`).
    fn icon(&self, cx: &App) -> Option<Extension> {
        let kind = self.chosen_kind(cx)?;
        Some(Extension { icon: kind.icon.clone(), hovered_icon: kind.icon.clone(), before_text: true, ..Extension::plain() })
    }
}

/// Opens `popup` in a window of its own centered in `parent` (`showCenteredInCurrentWindow`). It
/// is dismissed as another of the app's windows takes the focus (`setCancelOnClickOutside`), but
/// stays while the app is inactive (`setCancelOnWindowDeactivation(false)`), and closes itself once
/// it has an answer.
pub fn show(popup: Entity<InputPopup>, parent: &mut Window, cx: &mut App) {
    let size = popup.update(cx, |popup, cx| {
        popup.width = None;
        let size = popup.size(parent, cx);
        popup.window_size = Some(size);
        size
    });
    let inset = 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
    let size = gpui::size(size.width + inset, size.height + inset);
    let origin = crate::popup_window::centered(parent.bounds(), size, cx);
    let mut bounds = Bounds::new(crate::popup_window::shown_at(origin, crate::popup_window::default_content_border(cx)), size.map(px));
    if let Some(allowed) = crate::popup_window::allowed_bounds(parent, cx) {
        crate::help_tooltip::move_to_fit(&mut bounds, allowed);
    }
    // The hint goes with the popup, and keeps its place over the field as the title is dragged.
    popup.update(cx, |popup, cx| {
        let hint = popup.hint.clone();
        cx.subscribe_self(move |_, _: &InputPopupEvent, cx| hint.close(cx)).detach();
    });
    let shown = crate::component_popup::ComponentPopup {
        bounds,
        stays_when_inactive: true,
        dismissed: || InputPopupEvent::Dismissed,
        closes: |_| true,
    };
    crate::component_popup::show(popup, shown, parent, cx);
}

impl Render for InputPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size(window, cx);
        if self.window_size.is_some_and(|before| before != size) {
            self.window_size = Some(size);
            let inset = 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
            window.defer(cx, move |window, _| window.resize(gpui::size(px(size.width + inset), px(size.height + inset))));
        }
        let extension = self.icon(cx);
        let list = self.list_size(window, cx).and_then(|(_, height)| Some((self.choices.as_ref()?.0.clone(), height)));
        let focused = self.field.read(cx).has_focus(window);
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size;
        let background = theme.color_chain(&["NewClass.Panel.background", "Popup.background"], 0x26282C);
        let header = TitlePanel::height(cx);
        let title = TitlePanel::new(self.title.clone(), true).render(size.width, window, cx);
        let warning = matches!(self.message, Some(InputMessage::Warning(_)));
        // `JBUI.CurrentTheme.Focus.errorColor` and `warningColor`.
        let outline = match (warning, focused) {
            (false, true) => theme.color_or("Component.errorFocusColor", 0x9C4E4E),
            (false, false) => theme.color_or("Component.inactiveErrorFocusColor", 0x5E3838),
            (true, true) => theme.color_or("Component.warningFocusColor", 0xC29A50),
            (true, false) => theme.color_or("Component.inactiveWarningFocusColor", 0x5E4D33),
        };
        // With a message the field takes Darcula's border insets too (`ErrorBorder`).
        let inset = if self.message.is_some() { ERROR_INSET } else { 0. };
        let margins = gpui::Edges { left: px(FIELD_INSET + MARGIN), right: px(MARGIN), ..crate::form::field_margins() };
        let layout = field_extensions::layout(size.width, FIELD_HEIGHT, inset, margins, extension.as_slice());
        let icon = extension.iter().zip(&layout.holders).find_map(|(it, holder)| field_extensions::render_holder("kind", it, *holder));
        let line = popup::separator(theme);
        let (line_inset, _, _) = popup::selection(theme);
        let list = list.map(|(list, height)| {
            div().bg(popup::background(theme)).child(div().h(px(LINE)).mx(px(line_inset)).bg(line)).child(div().h(px(height)).child(list))
        });
        let field = div()
            .relative()
            .h(px(FIELD_HEIGHT))
            .w_full()
            .when(self.message.is_some(), |field| {
                // The outline `DarculaTextBorder` paints.
                field.child(
                    div().absolute().inset(px(OUTLINE_INSET)).rounded(px(OUTLINE_RADIUS)).border(px(OUTLINE_WIDTH)).border_color(outline),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(inset))
                    .bottom(px(inset))
                    .left(px(layout.text_left))
                    .right(px(layout.text_right))
                    .child(self.field.clone()),
            )
            .children(icon);
        let border = crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
        // `setMessage`: the hint's bottom 6 pixels above the field's text area.
        let message = self.message.clone().map(|message| match message {
            InputMessage::Error(text) => (text.to_string(), false),
            InputMessage::Warning(text) => (text.to_string(), true),
        });
        self.hint.show(message, gpui::point(px(border), px(border + header)), inset, window, cx);
        // `setMovable(true)`: the title moves the popup.
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut gpui::App| _ = this.update(cx, |_, cx| cx.emit(InputPopupEvent::Dismissed));
        let title = crate::popup_window::moved_by_title(title, close);
        let content = div().child(title).child(field).children(list);
        div()
            .key_context("InputPopup")
            .on_action(cx.listener(Self::perform))
            // The panel's own key listener, and the popup's key to cancel it, where the keymap has no such actions.
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.apply(cx),
                    "escape" => cx.emit(InputPopupEvent::Dismissed),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .size_full()
            .relative()
            .bg(background)
            .font(font)
            .text_size(font_size)
            .child(crate::popup_window::bordered(crate::popup_window::default_content_border(cx), content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;

    type Answers = Rc<RefCell<Vec<String>>>;

    fn shown(
        build: impl FnOnce(InputPopup, &mut Context<InputPopup>) -> InputPopup,
        cx: &mut TestAppContext,
    ) -> (Entity<InputPopup>, Answers, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (popup, mut cx) = cx.add_window_view(|window, cx| {
            let taken = |name: &str, _: &App| (name == "taken").then(|| InputMessage::Error("It exists".into()));
            let popup = InputPopup::new("New", false, taken, cx);
            window.focus(&popup.focus_handle(cx), cx);
            build(popup, cx)
        });
        let answers = Answers::default();
        let seen = answers.clone();
        cx.update(|window, cx| {
            window.activate_window();
            let answered = move |_: Entity<InputPopup>, event: &InputPopupEvent, _: &mut App| {
                seen.borrow_mut().push(match event {
                    InputPopupEvent::Applied(name) => name.clone(),
                    InputPopupEvent::Dismissed => "dismissed".into(),
                });
            };
            cx.subscribe(&popup, answered).detach();
        });
        cx.run_until_parked_with_frame();
        (popup, answers, cx)
    }

    /// The chosen kind or suggestions, and the field's text.
    fn state(popup: &Entity<InputPopup>, cx: &mut VisualTestContext) -> (String, String) {
        popup.read_with(cx, |popup, cx| {
            let chosen = popup.kind(cx).map_or_else(|| popup.suggestions(cx).join(" "), |kind| kind.to_string());
            (chosen, popup.field.read(cx).text().to_owned())
        })
    }

    fn after(keys: &str, popup: &Entity<InputPopup>, cx: &mut VisualTestContext) -> (String, String) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked_with_frame();
        state(popup, cx)
    }

    fn pair(chosen: &str, text: &str) -> (String, String) {
        (chosen.to_owned(), text.to_owned())
    }

    fn kinds() -> Vec<ItemKind> {
        let refuse = |name: &str| name.starts_with('x').then(|| InputMessage::Error("Not for JSON".into()));
        vec![
            ItemKind::new("text", "Text file"),
            ItemKind::new("html", "HTML file").usual_name("index.html"),
            ItemKind::new("json", "JSON file").validate(refuse),
        ]
    }

    #[gpui::test]
    fn enter_applies_a_name_that_is_free(cx: &mut TestAppContext) {
        let (popup, answers, mut cx) = shown(|popup, _| popup, cx);
        let cx = &mut cx;
        cx.simulate_keystrokes("enter");
        assert!(answers.borrow().is_empty());
        cx.simulate_input("taken");
        cx.simulate_keystrokes("enter");
        assert!(answers.borrow().is_empty() && popup.read_with(cx, |popup, _| popup.message.is_some()));
        cx.simulate_input("s");
        assert!(popup.read_with(cx, |popup, _| popup.message.is_none()));
        cx.simulate_keystrokes("enter escape");
        assert_eq!(*answers.borrow(), ["takens", "dismissed"]);
    }

    /// As in the reference's popup.
    #[gpui::test]
    fn the_keys_choose_a_kind_and_its_usual_name(cx: &mut TestAppContext) {
        let (popup, answers, mut cx) = shown(|popup, cx| popup.with_kinds(kinds(), None, cx), cx);
        let cx = &mut cx;
        assert_eq!(state(&popup, cx), pair("text", ""));
        assert_eq!(after("down", &popup, cx), pair("html", "index.html"));
        assert_eq!(after("down", &popup, cx), pair("json", ""));
        assert_eq!(after("down", &popup, cx), pair("text", ""));
        assert_eq!(after("up", &popup, cx), pair("json", ""));
        // A name of the user's own stays.
        cx.simulate_input("xy");
        assert_eq!(after("up", &popup, cx), pair("html", "xy"));
        assert_eq!(after("down enter", &popup, cx), pair("json", "xy"));
        assert!(answers.borrow().is_empty());
        assert_eq!(after("up enter", &popup, cx), pair("html", "xy"));
        assert_eq!(*answers.borrow(), ["xy"]);
    }

    #[gpui::test]
    fn a_name_can_choose_the_kind(cx: &mut TestAppContext) {
        let by_name = |name: &str, kind: &ItemKind| name.ends_with(&*kind.id);
        let (popup, _, mut cx) = shown(|popup, cx| popup.with_kinds(kinds(), None, cx).with_kinds_by_name(by_name), cx);
        let cx = &mut cx;
        cx.simulate_input("a.json");
        assert_eq!(state(&popup, cx), pair("json", "a.json"));
        // Not once the user has chosen.
        assert_eq!(after("up", &popup, cx), pair("html", "a.json"));
        cx.simulate_input(".text");
        assert_eq!(state(&popup, cx), pair("html", "a.json.text"));
    }

    /// As in the reference's popup.
    #[gpui::test]
    fn suggestions_are_found_and_taken(cx: &mut TestAppContext) {
        let all = [("src", "Source"), ("examples", "Source"), ("tests", "Test"), ("taken", "Test")];
        let all = all.map(|(name, source)| Suggestion { name: name.into(), icon: None, source: source.into() });
        let (popup, answers, mut cx) = shown(|popup, cx| popup.with_suggestions(all.into(), cx), cx);
        let cx = &mut cx;
        let rows = |cx: &mut VisualTestContext| {
            popup.read_with(cx, |popup, cx| popup.choices.as_ref().map(|(list, _)| list.read(cx).row_count())).expect("a list")
        };
        assert_eq!(state(&popup, cx), pair("", ""));
        assert_eq!(after("down", &popup, cx), pair("src", "src"));
        assert_eq!(after("shift-down shift-down", &popup, cx), pair("src examples tests", "src"));
        assert_eq!(rows(cx), 4);
        assert_eq!(after("enter", &popup, cx), pair("src examples tests", "src"));
        assert_eq!(answers.borrow().len(), 1);
        // One of them can't be.
        cx.simulate_keystrokes("shift-down enter");
        assert_eq!(answers.borrow().len(), 1);
        popup.update(cx, |popup, cx| popup.initial_value("", cx));
        cx.simulate_input("es");
        assert_eq!((state(&popup, cx), rows(cx)), (pair("", "es"), 2));
        cx.simulate_input("z");
        assert_eq!((state(&popup, cx), rows(cx)), (pair("", "esz"), 0));
        cx.simulate_keystrokes("down enter");
        assert_eq!(answers.borrow().last().map(String::as_str), Some("esz"));
    }

    #[gpui::test]
    fn a_double_click_applies(cx: &mut TestAppContext) {
        let (popup, answers, mut cx) = shown(|popup, cx| popup.with_kinds(kinds(), None, cx), cx);
        let cx = &mut cx;
        // The rows are below the title, the field, the line and the list's room.
        let row = cx.read(|cx| gpui::point(px(40.), px(TitlePanel::height(cx) + FIELD_HEIGHT + LINE + LIST_TOP + 30.)));
        cx.simulate_click(row, gpui::Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(state(&popup, cx), pair("html", "index.html"));
        assert!(answers.borrow().is_empty());
        cx.update(|window, cx| assert!(popup.read(cx).field.read(cx).has_focus(window)));
        for click_count in [1, 2] {
            let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_event(gpui::MouseDownEvent { button, position: row, modifiers, click_count, first_mouse: false });
            cx.simulate_event(gpui::MouseUpEvent { button, position: row, modifiers, click_count });
        }
        assert_eq!(*answers.borrow(), ["index.html"]);
    }
}
