// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/popup/list/ListPopupImpl.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionButton.java (showActionGroupPopup)
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ToolWindowContentUi.java
// - platform/platform-impl/src/com/intellij/ui/popup/list/PopupListElementRenderer.java
// - platform/platform-api/src/com/intellij/ui/popup/list/GroupedItemsListRenderer.java
// - platform/platform-impl/src/com/intellij/ui/popup/list/PopupInlineActionsSupportImpl.kt
// - platform/platform-impl/src/com/intellij/ui/popup/list/InlineActionsUtil.kt
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (scaleIconToSize)
// - platform/platform-api/src/com/intellij/openapi/ui/popup/util/PopupUtil.java (configListRendererFixedHeight)
// - platform/platform-impl/src/com/intellij/ui/popup/list/ComboBoxPopup.java
// - platform/platform-api/src/com/intellij/ui/ScrollingUtil.java
// - platform/platform-impl/src/com/intellij/ui/ListExpandableItemsHandler.java
// - platform/platform-api/src/com/intellij/ui/components/JBViewport.java (getPreferredScrollableViewportSize)
// - platform/util/ui/src/com/intellij/ui/TitlePanel.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Popup)

//! A list popup (`ListPopupImpl`, as `JBPopupFactory.createActionGroupPopup` makes them): a title
//! in its header, then rows of an icon, text and shortcut, with separators; the first enabled row
//! selected, the mouse and the arrows moving the selection, Enter or a click choosing it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled, Window, div, point, px,
};

mod mouse;

use crate::badge::AnyIcon;
use crate::keep_popup::{KeepPopup, Toggles};
use crate::lcr_row;
use crate::text_metrics::{clip_string, java_string_width};
use crate::title_panel::TitlePanel;
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics, icon};

/// `List.rowHeight`, each row fixed at it (`configListRendererFixedHeight`).
fn row_height(cx: &App) -> f32 {
    crate::current_theme::list::row_height(cx.theme()).into()
}
/// `Popup.Selection.leftRightInset` and `Popup.Selection.innerInsets` (0, 8): the selection's
/// distance to the list's sides, and the content's to the selection's.
const SELECTION_INSET: f32 = 8.;
const INNER_INSET: f32 = 8.;
const SELECTION_ARC: f32 = 8.;
/// The icon and the gap after it (`ActionsList.icon.gap` less 2).
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = GROUPED_ICON_GAP - 2.;
const GROUPED_ICON_GAP: f32 = 6.;
/// `Popup.separatorInsets` (4, 8): the line 4 down, 8 in from the sides, in a row 9 tall.
const SEPARATOR_HEIGHT: f32 = 9.;
const SEPARATOR_INSET_Y: f32 = 4.;
const SEPARATOR_INSET_X: f32 = 8.;
/// `Popup.Body.bottomInsetNoAd`.
const BOTTOM_INSET: f32 = 8.;
/// `ListPopupImpl.DEFAULT_MAX_ROW_COUNT`.
const DEFAULT_MAX_ROW_COUNT: usize = 30;
/// `PopupChooserBuilder.myVisibleRowCount`.
const CHOOSER_ROW_COUNT: usize = 15;
/// `ScrollingUtil.ROW_PADDING`: the rows kept in view beyond the one moved to.
const ROW_PADDING: usize = 2;
/// The sides of `CustomComboPopup.customizeListRendererComponent`'s border, in a [`ListStyle::flat`] list.
const FLAT_INSET: f32 = 8.;
/// `UIUtil.getListCellHPadding`, the sides of `ColoredListCellRenderer`'s padding.
pub(crate) const COLORED_CELL_PADDING: f32 = 7.;

/// Where the grey text after an item's own starts, from that, with a `ColoredListCellRenderer`: three blanks are appended between them
/// (`RefWithTreeCellRenderer`).
pub(crate) fn colored_comment_x(text: &str, font: &gpui::Font, size: Pixels, window: &Window) -> f32 {
    use crate::text_metrics::java_text_width;
    java_text_width(text, font, size, window) + java_text_width("   ", font, size, window)
}
/// The number column's room before its "W" (`JBUI.insetsLeft(4)`) and after it
/// (`ActionsList.mnemonicsInsets`).
const MNEMONIC_LEFT: f32 = 4.;
const MNEMONIC_RIGHT: f32 = 8.;
/// The secondary text's room before it (`mySecondaryTextLabel`'s border).
const SECONDARY_GAP: f32 = 6.;
/// `mySecondaryIconLabel`'s border: `ActionsList.elementIconGap()` and a pixel before the icon, and one after it.
const SECOND_ICON_LEFT: f32 = 6. + 1.;
const SECOND_ICON_RIGHT: f32 = 1.;

/// An entry of the list.
#[derive(Clone, Debug)]
pub enum ListEntry {
    Item(ListItem),
    Separator,
    /// A separator with a caption (`ListSeparator` with a text, drawn by `GroupHeaderSeparator`);
    /// its line is left out above the first row (`setHideLine`).
    Header(SharedString),
}

/// A row its owner draws (a renderer of its own): its height, its width with the row's insets,
/// the selection's color where it isn't the list's, and how it draws, given whether it is
/// selected.
#[derive(Clone)]
pub struct CustomRow {
    pub height: f32,
    pub width: f32,
    pub selection: Option<gpui::Hsla>,
    /// The selection's distance to the sides, where it isn't the list's.
    pub inset: Option<f32>,
    pub background: Option<gpui::Hsla>,
    pub render: std::rc::Rc<dyn Fn(bool, &mut Window, &mut App) -> gpui::AnyElement>,
}

impl std::fmt::Debug for CustomRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomRow").field("height", &self.height).field("width", &self.width).finish()
    }
}

/// A button at the end of a selected row (`ActionUtil.INLINE_ACTIONS`), which chooses `id`.
#[derive(Clone, Debug)]
pub struct InlineButton {
    pub id: SharedString,
    pub text: SharedString,
    pub icon: SharedString,
    /// What else can be done with the row: a next step that it opens, its popup staying ([`PopupWindow`]).
    pub more: Vec<ListEntry>,
    /// It asks the popup's owner for the row's [next step](ListPopupEvent::Step).
    pub opens_step: bool,
}

impl InlineButton {
    /// `AllIcons.Actions.More`: the button for a row's other actions.
    pub fn more(entries: Vec<ListEntry>, cx: &App) -> Self {
        let text = crate::popup_menu::ActionTexts::message("messages.IdeBundle", "inline.actions.more.actions.text", &[], cx);
        Self {
            id: "".into(),
            text: text.unwrap_or_default().into(),
            icon: jolt_icons::expui::general::MORE_VERTICAL.into(),
            more: entries,
            opens_step: false,
        }
    }

    /// `isMoreButton`: it shows a next step.
    fn is_more(&self) -> bool {
        self.opens_step || !self.more.is_empty()
    }
}

/// How a popup numbers its items (`ActionSelectionAid`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Numbering {
    #[default]
    None,
    /// `NUMBERING`: 1 to 9, then 0, and none after.
    Digits,
    /// `ALPHA_NUMBERING`: letters from A after the digits.
    DigitsAndLetters,
}

/// Stands for the check mark of a toggle that is on ([`ListItem::checked`]), whose icon depends on
/// the theme and the row's state.
const CHECKMARK: &str = "checkmark";
/// Stands for the icon of an item that has none but keeps the room for it, as the others may have one (`EmptyIcon.ICON_16`).
pub const EMPTY_ICON: &str = "empty";

#[derive(Clone, Debug)]
pub struct ListItem {
    pub id: SharedString,
    pub text: SharedString,
    pub shortcut: Option<SharedString>,
    pub icon: Option<SharedString>,
    /// The dot in the icon's corner, and the icon drawn over it.
    pub badge: Option<gpui::Hsla>,
    pub mark: Option<&'static str>,
    pub buttons: Vec<InlineButton>,
    pub enabled: bool,
    /// Grey text in a column after the text (`OptionListCellRenderer`'s option).
    pub column: Option<SharedString>,
    /// Gray text right after the text (a `<span>` of an action's text).
    pub note: Option<SharedString>,
    /// Gray text a gap after the text (a `listCellRenderer`'s second one), in a combo box's list.
    pub comment: Option<SharedString>,
    /// Gray text at the row's end, before the shortcut (`ActionUtil.SECONDARY_TEXT`).
    pub secondary: Option<SharedString>,
    /// The secondary text's font, where a `SimpleColoredComponent` of its own shows it, with that component's padding.
    pub secondary_font: Option<ItemFont>,
    /// An icon after the text, such as a [`Badge`](crate::badge::Badge) (`ActionUtil.SECONDARY_ICON`), or at the row's end before the
    /// secondary text (`SECONDARY_ICON_RIGHT_ALIGNED`).
    pub second_icon: Option<AnyIcon>,
    pub second_icon_at_end: bool,
    /// The icon while the row is selected (`ListPopupStep.getSelectedIconFor`), where it differs.
    pub selected_icon: Option<SharedString>,
    /// Drawn by its owner rather than as an icon, a text and a shortcut.
    pub custom: Option<CustomRow>,
    /// The text in bold (`SimpleTextAttributes.REGULAR_BOLD_ATTRIBUTES`), and its level: a space
    /// and the row's gap before it for each (`SchemesComboRenderer`).
    pub bold: bool,
    pub indent: usize,
    /// The text's font, where it isn't the list's.
    pub font: Option<ItemFont>,
    /// The row's tooltip (`listCellRenderer`'s `toolTipText`).
    pub tooltip: Option<SharedString>,
    /// It opens a next step (`hasSubstep`): the arrow at its end, Right chooses it.
    pub submenu: bool,
    /// A toggle, on or off: the rows keep room for its check mark (`ActionStepBuilder.calcMaxIconSize`).
    pub toggle: bool,
    /// Shown but not working yet (`crate::unported`): the row carries the unported mark.
    pub unported: bool,
    /// Whether the item shows while the popup's speed search holds a pattern, or only then.
    pub search: SearchShow,
    /// The letter or digit that chooses it (`MnemonicsSearch`).
    pub mnemonic: Option<char>,
    /// The text's color, where it isn't the list's; a selected one has the selection's.
    pub color: Option<gpui::Hsla>,
    /// The icon's color, where it isn't its own (`ColorizeProxyIcon`).
    pub icon_color: Option<gpui::Hsla>,
    /// What typing finds it by besides its text (`ListPopupStep.getIndexedString`).
    pub indexed: Option<SharedString>,
}

/// A row's own font (`listCellRenderer`'s `text { font = … }`, `SimpleColoredComponent.setFont`).
#[derive(Clone, Debug, PartialEq)]
pub struct ItemFont {
    pub font: gpui::Font,
    /// The list's size, when none.
    pub size: Option<Pixels>,
    /// Whether the text counts for the list's width. The renderers of the font lists give their rows one
    /// (`FontInfoRendererBuilder`'s `rowWidth`, `FontFamilyCombo.ITEM_WIDTH`).
    pub counts: bool,
}

impl ItemFont {
    pub fn metrics(&self, list_size: Pixels, cx: &App) -> FontMetrics {
        FontMetrics::new(&self.font.family, self.size.unwrap_or(list_size), self.font.weight, cx)
    }
}

/// The padding of a `SimpleColoredComponent` and its border, before its text.
pub(crate) const COLORED_ROW_INSET: f32 = crate::colored_text::IPAD_LEFT + crate::colored_text::TEXT_BORDER;

/// When an item shows in a popup with a speed search (`ListPopupImpl.shouldBeShowing` as
/// `FlatSpeedSearchPopup` and its subclasses decide).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchShow {
    /// Always, matching the pattern while there is one.
    #[default]
    Always,
    /// Only while searching (a `SpeedsearchAction`), matching the pattern.
    OnlyWhileSearching,
    /// Only while not searching (as a group, flattened while searching).
    NotWhileSearching,
}

/// `MenuItemPresentationFactory`, as the popup of a toolbar button's group has it: no actions' icons unless menus show
/// them. A toggle keeps its check mark.
pub fn shown_icons(mut entries: Vec<ListEntry>, cx: &App) -> Vec<ListEntry> {
    if !crate::UiSettings::get(cx).icons_in_menus {
        for entry in &mut entries {
            if let ListEntry::Item(item) = entry
                && !item.toggle
            {
                item.icon = None;
            }
        }
    }
    entries
}

/// A popup's entries from a group's menu entries (`ActionGroupPopup`'s list): each item with its
/// icon, shortcut and state, a group that opens a popup as an item with an arrow, and the separators that show.
pub fn from_menu(entries: Vec<crate::popup_menu::MenuEntry>) -> Vec<ListEntry> {
    use crate::popup_menu::{MenuEntry, MenuIcon};
    let entries = entries
        .into_iter()
        // A group that would compute its children, left without any (`hideIfNoVisibleChildren`).
        .filter(|entry| !matches!(entry, MenuEntry::Item(item) if item.submenu.as_ref().is_some_and(Vec::is_empty)))
        .map(|entry| match entry {
            MenuEntry::Separator => ListEntry::Separator,
            MenuEntry::Header(text) => ListEntry::Header(text),
            MenuEntry::Item(item) => ListEntry::Item(ListItem {
                toggle: item.icon.state().is_some(),
                unported: item.unported,
                submenu: item.submenu.is_some(),
                icon: match item.icon {
                    MenuIcon::Path(path) | MenuIcon::Toggle { path, .. } => Some(path),
                    // Rows have pills after their texts only.
                    MenuIcon::Badge(_) => None,
                    MenuIcon::Checked => Some(CHECKMARK.into()),
                    MenuIcon::None | MenuIcon::Unchecked => None,
                },
                shortcut: item.shortcut,
                enabled: item.enabled,
                ..ListItem::new(item.id, item.text)
            }),
        })
        .collect();
    trim_separators(entries)
}

/// `ActionPopupStep`'s separators (`appendAction`): the last one before an item shows, with its text if it has one; none at
/// the end, and at the start only one with a text.
pub fn trim_separators(entries: Vec<ListEntry>) -> Vec<ListEntry> {
    let mut trimmed: Vec<ListEntry> = Vec::with_capacity(entries.len());
    let mut separator = None;
    for entry in entries {
        if !matches!(entry, ListEntry::Item(_)) {
            separator = Some(entry);
            continue;
        }
        trimmed.extend(separator.take().filter(|shown| !trimmed.is_empty() || matches!(shown, ListEntry::Header(_))));
        trimmed.push(entry);
    }
    trimmed
}

/// ActionStepBuilder.buildGroup uses Utils.EMPTY_MENU_FILLER for empty groups.
pub fn empty_menu() -> Vec<ListEntry> {
    vec![ListEntry::Item(ListItem::new("EmptyMenuFiller", "Nothing here"))]
}

impl ListItem {
    /// The width of its secondary text, with the padding after it.
    fn secondary_text_width(&self, text: &str, font: &gpui::Font, size: Pixels, window: &Window) -> f32 {
        match &self.secondary_font {
            Some(own) => {
                let width = crate::text_metrics::java_text_width(text, &own.font, own.size.unwrap_or(size), window);
                width.ceil() + COLORED_ROW_INSET
            }
            None => f32::from(java_string_width(text, font, size, window)),
        }
    }

    /// The room for its secondary text in a list with this font.
    fn secondary_width(&self, font: &gpui::Font, size: Pixels, window: &Window) -> f32 {
        let Some(text) = &self.secondary else { return 0. };
        let before = if self.secondary_font.is_some() { COLORED_ROW_INSET } else { SECONDARY_GAP };
        before + self.secondary_text_width(text, font, size, window)
    }

    /// Marks the item as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// Sets whether the item is enabled as its owner presents it (`Presentation.setEnabled`): the
    /// owner handles it, so it isn't unported.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.unported = false;
    }

    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            shortcut: None,
            icon: None,
            badge: None,
            second_icon: None,
            second_icon_at_end: false,
            mark: None,
            buttons: Vec::new(),
            enabled: true,
            unported: false,
            column: None,
            note: None,
            selected_icon: None,
            comment: None,
            secondary: None,
            secondary_font: None,
            custom: None,
            bold: false,
            font: None,
            indent: 0,
            tooltip: None,
            submenu: false,
            toggle: false,
            search: SearchShow::Always,
            mnemonic: None,
            color: None,
            icon_color: None,
            indexed: None,
        }
    }

    pub fn indexed(mut self, indexed: impl Into<SharedString>) -> Self {
        self.indexed = Some(indexed.into());
        self
    }

    /// Whether what is typed finds it (`WizardPopup.shouldBeShowing`).
    fn matches(&self, matcher: &crate::name_matcher::MinusculeMatcher) -> bool {
        match &self.indexed {
            Some(indexed) => matcher.matches(&format!("{}{}{indexed}", self.text, crate::speed_search::HARD_SEPARATORS)),
            None => matcher.matches(&self.text),
        }
    }

    pub fn color(mut self, color: Option<gpui::Hsla>) -> Self {
        self.color = color;
        self
    }

    pub fn mnemonic(mut self, mnemonic: char) -> Self {
        self.mnemonic = Some(mnemonic);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn search(mut self, search: SearchShow) -> Self {
        self.search = search;
        self
    }

    pub fn submenu(mut self, submenu: bool) -> Self {
        self.submenu = submenu;
        self
    }

    /// A row with a next step that also does something when it is chosen (`hasSubstep` and `isFinal`): it has no arrow, but a button for
    /// its [step](ListPopupEvent::Step) while it is selected.
    pub fn with_step(mut self, cx: &App) -> Self {
        self.buttons.push(InlineButton { opens_step: true, ..InlineButton::more(Vec::new(), cx) });
        self
    }

    /// Choosing it does something, and its next step has a button.
    fn has_step_button(&self) -> bool {
        self.buttons.iter().any(|button| button.opens_step)
    }

    fn has_step(&self) -> bool {
        self.submenu || self.has_step_button()
    }

    pub fn selected_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.selected_icon = Some(icon.into());
        self
    }

    /// A toggle that is on (`ActionStepBuilder.calcRawIcons`): `LafIconLookup`'s check mark, its
    /// selected variant on the selected row.
    pub fn checked(self) -> Self {
        self.icon(CHECKMARK)
    }

    /// A toggle that is on or off.
    pub fn toggle(self, on: bool) -> Self {
        let item = Self { toggle: true, ..self };
        if on { item.checked() } else { item }
    }

    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn column(mut self, column: impl Into<SharedString>) -> Self {
        self.column = Some(column.into());
        self
    }
}

/// Separators only between items.
fn tidy(entries: Vec<ListEntry>) -> Vec<ListEntry> {
    let mut out: Vec<ListEntry> = Vec::new();
    for entry in entries {
        if !matches!(entry, ListEntry::Separator) || matches!(out.last(), Some(ListEntry::Item(_))) {
            out.push(entry);
        }
    }
    if matches!(out.last(), Some(ListEntry::Separator)) {
        out.pop();
    }
    out
}

/// An item's icon and its icon while selected.
pub type ItemIcons = (Option<SharedString>, Option<SharedString>);
/// What a click on an item's icon does, and the icons the item takes then.
type IconClickHandler = std::rc::Rc<dyn Fn(&SharedString, &mut App) -> Option<ItemIcons>>;
/// Runs a keymap action bound in the popup's key context, telling whether it ran it.
type ActionHandler = std::rc::Rc<dyn Fn(&str, &mut App) -> bool>;

/// What the title's button chooses in a list that has it.
pub const PIN: &str = "$pin";

pub enum ListPopupEvent {
    Chosen(SharedString),
    /// The next step of a row that also [does something](ListItem::with_step).
    Step(SharedString),
    /// A row's other actions are asked for ([`InlineButton::more`]). [`PopupWindow`] shows them, and has the popup tell the one
    /// chosen.
    More(Vec<ListEntry>),
    /// The pointer selected another row, in a popup whose submenus show on hover: the step after this one closes.
    Hovered,
    Dismissed,
}

/// How a list popup looks where its owner sets it: its least width and its list's background.
#[derive(Clone, Copy, Debug, Default)]
pub struct ListStyle {
    /// Its size with its border, whatever it holds (`JBPopup.setSize`).
    pub size: Option<gpui::Size<f32>>,
    pub initial: Option<&'static str>,
    /// The item selected at first, by its place among the items (`getDefaultOptionIndex`).
    pub initial_index: Option<usize>,
    /// No item is selected at first.
    pub nothing_chosen: bool,
    /// Only a row with an icon keeps room for it (a plain `BaseListPopupStep`'s rows, which have no
    /// `EmptyIcon`s, unlike an action group's).
    pub own_icon_room: bool,
    pub empty_action: Option<(&'static str, &'static str, &'static str)>,
    pub search_hint: Option<&'static str>,
    pub min_width: f32,
    /// It is `min_width` wide whatever its rows ask for (`CustomComboPopup.show`), and a label too long for it is shortened.
    pub fixed_width: bool,
    /// `JBPopup.setMinimumSize`'s height: background shows under a shorter list.
    pub min_height: f32,
    /// The list's own width (`JList.setPreferredSize`), which cuts longer rows off; the scroll
    /// pane adds a bar's.
    pub width: Option<f32>,
    /// The list's empty text (`JBList.getEmptyText`), "Nothing to show" by default.
    pub empty_text: Option<&'static str>,
    /// How tall an empty list is, which then says nothing.
    pub empty_height: Option<f32>,
    pub background: Option<gpui::Hsla>,
    /// Where its bottom goes, in its owner's window, when it doesn't fit below its position on the
    /// screen.
    pub above: Option<f32>,
    /// Its bottom goes at its position (`EditorBasedStatusBarPopup.showPopup`).
    pub rises: bool,
    /// A border around each separator (`createSeparator`'s, vertical and horizontal).
    pub separator_border: (f32, f32),
    /// A renderer of its own (a `SimpleColoredComponent`, as `OptionListCellRenderer`): every row
    /// keeps the icon column (an empty icon where it has none), the text after the icon's gap and
    /// the component's 1 pixel border, and the items' columns this far after the longest text.
    pub colored_renderer: Option<ColoredRenderer>,
    /// Choosing an item leaves the popup open (a list whose items toggle).
    pub keep_open: bool,
    /// A `PopupChooserBuilder`'s list, whose title has the empty icon of `ComponentPopupBuilder`'s
    /// popups.
    pub chooser: bool,
    /// The rows are drawn by a plain `GroupedItemsListRenderer`: one label for the icon and the text, with all of
    /// `ActionsList.icon.gap` between them.
    pub grouped_renderer: bool,
    /// The icons' column has all of that gap once more (a renderer with a `createIconBar` of its own, which has a border).
    pub bordered_icons: bool,
    /// The rows are `SimpleColoredComponent`s with their own padding around the text (`GroupedComboBoxRenderer`).
    pub colored_rows: bool,
    /// The title is HTML in IntelliJ, which measures it differently.
    pub html_title: bool,
    /// The title of a `chooser` moves the popup (`setMovable`), as that of a list popup always does.
    pub movable: bool,
    /// `setCouldPin`: a button in the title chooses [`PIN`].
    pub could_pin: bool,
    /// A step of a popup that has a parent (`WizardPopup`'s child): Left closes it, as Escape does.
    pub nested: bool,
    /// The items' numbers, in a column before their texts, which choose them.
    pub numbering: Numbering,
    /// The width of the empty icon (`EmptyIcon`) that items without one have, where no item has a wider one.
    pub empty_icon: Option<f32>,
    /// The items' icons drawn smaller, centered in a slot (`SizedIcon`, as the Paths filter's
    /// recent paths show their check), as (slot, icon) sizes.
    pub sized_icons: Option<(f32, f32)>,
    /// The rows shown before the list scrolls (`setMaxRowCount`), 30 by default and 15 in a chooser.
    pub max_rows: Option<usize>,
    /// No half a cell after them (`BasicComboPopup.getPopupHeightForRowCount`).
    pub whole_rows: bool,
    /// A combo box's list (`ComboBoxPopup`), which loses its top inset under the speed search's
    /// field. Its rows are a `listCellRenderer`'s: only a row with an icon keeps room for it, and a text is
    /// as wide as its `TextLayout`, rounded up (`SimpleColoredComponent`).
    pub combo_box: bool,
    /// A combo box's Swing popup whose renderer isn't a row of its own (`ComboBoxPopup.isRendererWithInsets`): no insets
    /// around the rows, nor around the selection.
    pub flat: bool,
    /// The rows of a combo box's `flat` list are a `ColoredListCellRenderer`'s: the icon is at its padding, and the popup's border
    /// around it moves the text only.
    pub colored_cells: bool,
    /// The separators are lines from side to side without any room around them.
    pub plain_separators: bool,
    /// Its renderer asks for the selection of a list with the focus, which a combo box's never has
    /// (`RenderingUtil.getSelectionBackground`, as `SimpleListCellRenderer` does).
    pub unfocused: bool,
    /// Typing filters the items ([`ListPopup::with_speed_search`]).
    pub speed_search: bool,
    /// The action whose shortcut also chooses the selected item (`IntentionHintComponent`'s
    /// `activateSelectedElement`).
    pub choosing_action: Option<&'static str>,
    /// A plain list whose rows are `SimpleColoredComponent`s in `SelectablePanel`s without insets.
    pub cells: Option<Cells>,
    /// Typing leaves the popup as large as it is (`ListWithFilter.setAutoPackHeight(false)`).
    pub keeps_size: bool,
    /// A key context of the popup's own besides `ListPopup`, where its owner binds keymap actions
    /// it registers on the popup (`registerCustomShortcutSet` on its content).
    pub key_context: Option<&'static str>,
}

impl ListStyle {
    /// A popup of an action group's items (`ActionPopupStep`), which typing filters (`isSpeedSearchEnabled`). One of anything else
    /// does so only where IntelliJ's says so.
    pub fn actions() -> Self {
        Self { speed_search: true, ..Self::default() }
    }
}

/// A row renderer built on `SimpleColoredComponent`: its icon gap, and the room before the items'
/// columns.
#[derive(Clone, Copy, Debug, Default)]
pub struct ColoredRenderer {
    pub icon_gap: f32,
    pub column_gap: f32,
    /// The icon column only when an item has an icon (`ActionStepBuilder`'s empty icons, for a
    /// renderer whose icon label keeps its gap, `PopupListElementRendererWithIcon`); otherwise
    /// every row keeps it.
    pub icon_when_any: bool,
}

/// Such rows: the list's border, the renderer's `ipad` at the sides, and a selected row's text color.
#[derive(Clone, Copy, Debug)]
pub struct Cells {
    pub border: f32,
    pub ipad: f32,
    pub selection_foreground: gpui::Hsla,
}

impl ListStyle {
    /// `BasicOptionButtonUI.OptionButtonPopup`: at least as wide as the button less its insets (New
    /// UI), over the main button's background.
    pub fn option_button(min_width: f32, cx: &App) -> Self {
        Self {
            min_width,
            background: Some(cx.theme().color_chain(&["Button.background", "Panel.background"], 0x191A1C)),
            above: None,
            // `OptionButtonPopup`'s renderer: `JBUI.Borders.empty(2, 6)` around its separators.
            separator_border: (2., 6.),
            ..Default::default()
        }
    }
}

/// The popup menu of a row, given its id (`PopupHandler` on the list): its entries, and what runs the one chosen.
#[derive(Clone)]
pub struct RowMenu {
    pub entries: std::rc::Rc<dyn Fn(&SharedString, &mut App) -> gpui::Task<Vec<crate::popup_menu::MenuEntry>>>,
    pub choose: std::rc::Rc<dyn Fn(SharedString, SharedString, &mut App)>,
}

thread_local! {
    /// Where on the screen the click was that chose the last entry of a list; none after a key.
    static CHOSEN_AT: std::cell::Cell<Option<Point<Pixels>>> = const { std::cell::Cell::new(None) };
    /// The list popups made, for `describe_open`.
    static OPEN_LISTS: std::cell::RefCell<Vec<gpui::WeakEntity<ListPopup>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where the pointer is on the screen as an entry of a list has just been chosen (`MouseInfo.getPointerInfo`), if by a click.
pub fn chosen_at() -> Option<Point<Pixels>> {
    CHOSEN_AT.get()
}

/// Chooses the enabled item `id` of the newest list popup that holds it, as `crate::popup_menu::choose_open` does.
pub(crate) fn choose_open(id: &str, cx: &mut App) -> bool {
    let lists = OPEN_LISTS.with_borrow(|lists| lists.iter().filter_map(|list| list.upgrade()).collect::<Vec<_>>());
    let text = |entry: &ListEntry| match entry {
        ListEntry::Item(item) if item.enabled && item.id.as_ref() == id => Some(item.text.clone()),
        _ => None,
    };
    let found = lists.into_iter().rev().find_map(|list| list.read(cx).entries.iter().find_map(text).map(|text| (list, text)));
    let Some((list, text)) = found else { return false };
    let id = SharedString::from(id.to_owned());
    crate::popup_menu::ActionListener::before(&id, Some(text), cx);
    list.update(cx, |_, cx| cx.emit(ListPopupEvent::Chosen(id)));
    true
}

/// The entries of the list popups alive, as `crate::popup_menu::describe_open` lists them, each
/// headed by the popup's title.
pub(crate) fn describe_open(cx: &App) -> Vec<String> {
    let lists = OPEN_LISTS.with_borrow(|lists| lists.iter().filter_map(|list| list.upgrade()).collect::<Vec<_>>());
    lists
        .into_iter()
        .map(|list| {
            let list = list.read(cx);
            let mut out = list.title.as_ref().map(|title| format!("title: {title}\n")).unwrap_or_default();
            for entry in &list.entries {
                match entry {
                    ListEntry::Separator => out.push_str("---\n"),
                    ListEntry::Header(text) => out.push_str(&format!("--- {text}\n")),
                    ListEntry::Item(item) => {
                        let mut flags = Vec::new();
                        // A toggle that is on shows the check mark (`checked`).
                        if item.icon.as_deref() == Some(CHECKMARK) {
                            flags.push("checked");
                        }
                        if !item.enabled {
                            flags.push("disabled");
                        }
                        if item.unported {
                            flags.push("unported");
                        }
                        out.push_str(&crate::popup_menu::describe_line(
                            "",
                            &item.text,
                            item.submenu,
                            item.shortcut.as_deref(),
                            &flags,
                            &item.id,
                        ));
                    }
                }
            }
            out
        })
        .collect()
}

pub struct ListPopup {
    search: Option<gpui::Entity<crate::text_field::TextField>>,
    /// Its size with all its rows, which it keeps while the field for `search` has text (`onSpeedSearchPatternChanged` packs nothing).
    unfiltered_size: Option<gpui::Size<f32>>,
    style: ListStyle,
    title: Option<SharedString>,
    entries: Vec<ListEntry>,
    /// How wide it was drawn last.
    drawn_width: f32,
    selected: Option<usize>,
    /// The selected row's active button (`ListWithInlineButtons`).
    selected_button: Option<usize>,
    /// Told of each item the selection moves to (`addListSelectionListener`).
    on_select: Option<std::rc::Rc<dyn Fn(&SharedString, &mut App)>>,
    /// Takes a key before the list does (`WizardPopup.registerAction`).
    on_key: Option<std::rc::Rc<dyn Fn(&gpui::Keystroke, &mut App) -> bool>>,
    /// See [`Self::with_on_mouse_move`].
    on_mouse_move: Option<std::rc::Rc<dyn Fn(Point<Pixels>, &mut App)>>,
    /// The popup menu of the selected row, and what shows it.
    row_menu: Option<RowMenu>,
    context_menu: crate::popup_menu::ContextMenu,
    mouse: mouse::ListMouse,
    /// Where its window is on the screen.
    screen_bounds: Option<gpui::Bounds<Pixels>>,
    /// Another window has taken the focus.
    left: bool,
    /// Its parents close with it (`disposeAllParents`).
    closes_all: bool,
    /// Told of a click on an item's icon, which then isn't chosen (as the Branch filter's stars
    /// toggle a favorite, `handleSelect` with `isIconAt`).
    on_icon_click: Option<IconClickHandler>,
    /// The text at the popup's bottom (`setAdText`).
    ad_text: Option<SharedString>,
    /// See [`Self::with_hint`].
    hint: Option<SharedString>,
    /// Runs the keymap actions bound in the popup's key context; true when it ran one.
    on_action: Option<ActionHandler>,
    /// The speed search (`WizardPopup.mySpeedSearch`): the pattern typed, the entries it filters
    /// and the popup's size when typing began, which it keeps.
    speed_search: Option<SpeedSearch>,
    /// Keeps the popup open for its toggles.
    toggles: Option<Toggles<ListEntry>>,
    /// Where it shows, in the window (`showInBestPositionFor`).
    focus_handle: FocusHandle,
    /// The list's scroll pane (`WizardPopup.createPopupComponent`) and its bar.
    scroll: gpui::ScrollHandle,
    scrollbar: gpui::Entity<crate::scrollbar::Scrollbar>,
    /// The hint showing a row cut off at the list's edge whole, keyed by the row, and the selection
    /// and the rows' count it last saw. Only a list with a width of its own cuts rows off.
    expandable: crate::expandable_items::ExpandableItemsHandler<usize>,
    expandable_seen: (Option<usize>, usize),
    scale_fit: Option<ScaleFit>,
}

/// `myShowSubmenuTimer`.
const SUBMENU_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// `QuickChangeIdeScaleAction.fitToUiScale` and its `PopupSession`.
struct ScaleFit {
    /// The UI's scale that the window fits.
    packed: f32,
    /// Where the mouse is in the popup, which stays there.
    mouse: Option<Point<Pixels>>,
}

impl EventEmitter<ListPopupEvent> for ListPopup {}

impl Focusable for ListPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.as_ref().map_or_else(|| self.focus_handle.clone(), |field| field.focus_handle(cx))
    }
}

impl ListPopup {
    pub fn new(title: Option<SharedString>, entries: Vec<ListEntry>, cx: &mut Context<Self>) -> Self {
        OPEN_LISTS.with_borrow_mut(|lists| {
            lists.retain(|list| list.upgrade().is_some());
            lists.push(cx.weak_entity());
        });
        let entries = tidy(entries);
        let selected = entries.iter().position(|entry| matches!(entry, ListEntry::Item(item) if item.enabled));
        let scroll = gpui::ScrollHandle::new();
        let scrollbar = crate::scrollbar::for_handle(&scroll, cx);
        Self {
            scroll,
            scrollbar,
            search: None,
            unfiltered_size: None,
            style: ListStyle::default(),
            title,
            entries,
            drawn_width: 0.,
            selected,
            selected_button: None,
            on_select: None,
            on_key: None,
            on_mouse_move: None,
            row_menu: None,
            context_menu: Default::default(),
            mouse: mouse::ListMouse::default(),
            closes_all: false,
            screen_bounds: None,
            left: false,
            on_icon_click: None,
            ad_text: None,
            hint: None,
            on_action: None,
            speed_search: None,
            toggles: None,
            focus_handle: cx.focus_handle(),
            expandable: Default::default(),
            expandable_seen: (None, 0),
            scale_fit: None,
        }
    }

    pub fn with_style(mut self, style: ListStyle) -> Self {
        self.style = style;
        // It selects the first item.
        if style.speed_search {
            self = self.with_speed_search();
        }
        if let Some(id) = style.initial {
            self = self.with_selected(id)
        }
        if let Some(id) = style.initial_index.and_then(|index| self.item_id(index)) {
            self = self.with_selected(&id)
        }
        if style.nothing_chosen {
            self.select_nothing();
        }
        self
    }

    fn item_id(&self, index: usize) -> Option<SharedString> {
        let items = self.entries.iter().filter_map(|entry| if let ListEntry::Item(item) = entry { Some(item.id.clone()) } else { None });
        items.skip(index).next()
    }

    /// AbstractPopup.setSpeedSearchAlwaysShown: a focusable filter over the list.
    pub fn searchable(mut self, hint: &str, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = crate::text_field::TextField::new(cx);
            field.set_placeholder(hint.to_owned());
            // The list moves on Up and Down.
            field.claim_keys(&["up", "down"]);
            field
        });
        let entries = self.entries.clone();
        cx.subscribe(&field, move |this, field, _, cx| {
            let query = field.read(cx).text();
            let matcher = crate::name_matcher::MatcherBuilder::new(&format!("*{query}"))
                .with_matching_mode(crate::name_matcher::MatchingMode::IgnoreCase)
                .with_separators(crate::speed_search::HARD_SEPARATORS)
                .build();
            this.entries = trim_separators(
                entries
                    .iter()
                    .filter(|e| match e {
                        ListEntry::Item(i) => query.is_empty() || i.matches(&matcher),
                        _ => true,
                    })
                    .cloned()
                    .collect(),
            );
            if this.entries.is_empty()
                && let Some((message, id, label)) = this.style.empty_action
            {
                this.entries = vec![ListEntry::Item(ListItem::new("", message).enabled(false)), ListEntry::Item(ListItem::new(id, label))];
            }
            this.selected = this.entries.iter().position(|e| matches!(e,ListEntry::Item(i) if i.enabled));
            cx.notify();
        })
        .detach();
        self.search = Some(field);
        self
    }

    fn search_action(&mut self, action: &crate::PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorDown" => self.step(true, cx),
            "EditorUp" => self.step(false, cx),
            "EditorEnter" => {
                if let Some(i) = self.selected {
                    self.choose(i, None, cx)
                }
            }
            "EditorEscape" => cx.emit(ListPopupEvent::Dismissed),
            _ => cx.propagate(),
        }
    }

    /// The item `id` selected first, where it can be (`preselectAction`).
    pub fn with_selected(mut self, id: &str) -> Self {
        if let Some(index) = self.entries.iter().position(|entry| matches!(entry, ListEntry::Item(item) if item.enabled && item.id == id)) {
            self.selected = Some(index);
        }
        self
    }

    /// Shows a label under the list, a gap below it (`GitPullDialog.createBranchFieldPopupComponent`).
    pub fn with_hint(mut self, hint: Option<SharedString>) -> Self {
        self.hint = hint;
        self
    }

    /// The text at the popup's bottom (`AbstractPopup.setAdText`, left aligned).
    pub fn with_ad_text(mut self, text: impl Into<SharedString>) -> Self {
        self.ad_text = Some(text.into());
        self
    }

    /// Typing filters the items (`ListPopupImpl`'s speed search): the pattern shows in a field at
    /// the top while it holds one.
    pub fn with_speed_search(mut self) -> Self {
        self.speed_search = Some(SpeedSearch {
            pattern: String::new(),
            all: self.entries.clone(),
            size: None,
            shown: Vec::new(),
            closest: Default::default(),
        });
        self.refilter();
        self
    }

    /// `ListPopupModel.rebuildLists` and `ListPopupImpl.onSpeedSearchPatternChanged`: the items to
    /// show, each separator carried to the next item shown, and the item whose text is the
    /// pattern, or else starts with it, selected, or else the first selectable one.
    fn refilter(&mut self) {
        let previous = self.selected_id();
        let Some(search) = &mut self.speed_search else { return };
        let holding = !search.pattern.is_empty();
        let matcher = holding.then(|| {
            crate::name_matcher::MatcherBuilder::new(&format!("*{}", search.pattern))
                .with_matching_mode(crate::name_matcher::MatchingMode::IgnoreCase)
                .with_separators(crate::speed_search::HARD_SEPARATORS)
                .build()
        });
        let upper = search.pattern.to_uppercase();
        let (mut full, mut starts) = (None, None);
        let mut entries = Vec::new();
        let mut separator: Option<ListEntry> = None;
        // The items shown, as their places among all entries and among those shown.
        let mut shown: Vec<(usize, usize)> = Vec::new();
        for (at, entry) in search.all.iter().enumerate() {
            match entry {
                ListEntry::Separator | ListEntry::Header(_) => separator = Some(entry.clone()),
                ListEntry::Item(item) => {
                    let passes = match item.search {
                        SearchShow::Always => true,
                        SearchShow::OnlyWhileSearching => holding,
                        SearchShow::NotWhileSearching => !holding,
                    } && matcher.as_ref().is_none_or(|matcher| item.matches(matcher));
                    if !passes {
                        continue;
                    }
                    // `GroupedItemsListRenderer.hasSeparator`: the first row has only one with a caption above it.
                    let is_shown = |separator: &ListEntry| !entries.is_empty() || !matches!(separator, ListEntry::Separator);
                    let separator = separator.take().filter(is_shown);
                    entries.extend(separator);
                    shown.push((at, entries.len()));
                    let text = item.text.to_uppercase();
                    if holding && full.is_none() && text == upper {
                        full = Some(entries.len());
                    }
                    if holding && starts.is_none() && text.starts_with(&upper) {
                        starts = Some(entries.len());
                    }
                    entries.push(entry.clone());
                }
            }
        }
        if self.style.chooser {
            // `ListWithFilter.onSpeedSearchPatternChanged`: refiltering clears the selection. The item selected before stays so
            // as the pattern goes.
            let (before, after) = (std::mem::take(&mut search.shown), shown.iter().map(|(at, _)| *at).collect::<Vec<_>>());
            search.closest.refiltered(&before, &after, &search.pattern, |at| match &search.all[at] {
                ListEntry::Item(item) => item.indexed.as_ref().unwrap_or(&item.text),
                _ => "",
            });
            search.shown = after;
            let is_previous = |at: usize| matches!(&entries[at], ListEntry::Item(item) if Some(&item.id) == previous.as_ref());
            let selected = if holding { search.closest.index() } else { shown.iter().position(|(_, at)| is_previous(*at)) };
            self.selected = shown.get(selected.unwrap_or(0)).map(|(_, at)| *at);
            self.entries = entries;
            return;
        }
        self.entries = entries;
        search.shown = shown.into_iter().map(|(at, _)| at).collect();
        let selectable = |index: usize| matches!(self.entries.get(index), Some(ListEntry::Item(item)) if item.enabled);
        self.selected =
            full.or(starts).filter(|&index| selectable(index)).or_else(|| (0..self.entries.len()).find(|&index| selectable(index)));
    }

    /// The speed search's pattern changed: the popup keeps its size from before typing, a
    /// `PopupChooserBuilder`'s its width only (`ListWithFilter`'s `popup.pack(false, true)`).
    fn set_pattern(&mut self, pattern: String, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.size(window, cx);
        let Some(search) = &mut self.speed_search else { return };
        search.size.get_or_insert(size);
        search.pattern = pattern;
        let selected = self.selected_id();
        self.refilter();
        if self.selected_id() != selected {
            self.tell_selected(cx);
        }
        if self.style.chooser && !self.style.keeps_size {
            self.pack_height(window, cx);
        }
        self.scroll.set_offset(Point::default());
        if let Some(selected) = self.selected {
            self.ensure_visible(selected, 0, cx);
        }
        cx.notify();
    }

    /// `AbstractPopup.pack(false, true)`.
    fn pack_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(size) = self.speed_search.as_mut().and_then(|search| search.size.take()) else { return };
        let natural = self.size(window, cx);
        // `calculateSizeForPack`: room for a horizontal scroll bar when the content is wider.
        let bar = if size.width < natural.width.max(self.pattern_width(window, cx)) { f32::from(crate::scrollbar::THICKNESS) } else { 0. };
        let height = natural.height + self.pattern_height(cx) + bar;
        if let Some(search) = &mut self.speed_search {
            search.size = Some(gpui::size(size.width, height));
        }
        window.resize(self.size_for_window(window, cx).map(px));
    }

    /// `on_action` runs the keymap actions bound in the popup's `key_context`, returning whether
    /// it ran the one given.
    pub fn with_on_action(mut self, on_action: impl Fn(&str, &mut App) -> bool + 'static) -> Self {
        self.on_action = Some(std::rc::Rc::new(on_action));
        self
    }

    fn perform(&mut self, action: &crate::PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match self.on_action.clone() {
            Some(on_action) if on_action(&action.id, cx) => {}
            _ => cx.propagate(),
        }
    }

    /// The popup's key contexts: `ListPopup`, and its own.
    fn key_contexts(&self) -> String {
        match self.style.key_context {
            Some(context) => format!("ListPopup {context}"),
            None => "ListPopup".to_owned(),
        }
    }

    /// `on_icon_click` runs for a click on an item's icon, instead of the item being chosen; the
    /// icons it returns replace the item's.
    pub fn with_on_icon_click(mut self, on_icon_click: impl Fn(&SharedString, &mut App) -> Option<ItemIcons> + 'static) -> Self {
        self.on_icon_click = Some(std::rc::Rc::new(on_icon_click));
        self
    }

    /// `on_select` runs as the selection moves to an item.
    pub fn with_on_select(mut self, on_select: impl Fn(&SharedString, &mut App) + 'static) -> Self {
        self.set_on_select(on_select);
        self
    }

    pub fn set_on_select(&mut self, on_select: impl Fn(&SharedString, &mut App) + 'static) {
        self.on_select = Some(std::rc::Rc::new(on_select));
    }

    /// Has the popup's window keep the size of its content when the scale of the UI changes, with what is under the mouse
    /// staying there.
    pub fn with_scale_fit(mut self) -> Self {
        self.scale_fit = Some(ScaleFit { packed: crate::ide_scale::factor(), mouse: None });
        self
    }

    fn fit_to_scale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let factor = crate::ide_scale::factor();
        let Some(fit) = self.scale_fit.as_mut().filter(|fit| fit.packed != factor) else { return };
        let before = std::mem::replace(&mut fit.packed, factor);
        // In the new units, in which everything in the popup is where it was.
        let shift = fit.mouse.map_or(Point::default(), |mouse| mouse.map(|value| value * (1. - before / factor)));
        // `AbstractPopup.pack(true, true)`, of a filtered list too.
        if self.speed_search.as_mut().is_some_and(|search| search.size.take().is_some()) {
            let natural = self.size(window, cx);
            let size = gpui::size(natural.width.max(self.pattern_width(window, cx)), natural.height + self.pattern_height(cx));
            if let Some(search) = &mut self.speed_search {
                search.size = Some(size);
            }
        }
        let bounds = window.bounds();
        let fitted = gpui::Bounds::new(bounds.origin - shift, self.size_for_window(window, cx).map(px));
        self.screen_bounds = Some(fitted);
        window.defer(cx, move |window, cx| crate::window_mouse::move_window(window, bounds, fitted, cx));
    }

    /// Follows the mouse for [`Self::fit_to_scale`] (`HoverListener`).
    fn render_scale_fit(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.scale_fit.as_ref()?;
        let popup = cx.weak_entity();
        let listen = move |_: gpui::Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let follow = move |popup: &gpui::WeakEntity<Self>, mouse: Option<Point<Pixels>>, cx: &mut App| {
                let keep = |popup: &mut Self, _: &mut Context<Self>| {
                    if let Some(fit) = &mut popup.scale_fit {
                        fit.mouse = mouse;
                    }
                };
                popup.update(cx, keep).ok();
            };
            let left = popup.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    follow(&popup, Some(event.position), cx);
                }
            });
            window.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    follow(&left, None, cx);
                }
            });
        };
        Some(gpui::canvas(|_, _, _| (), listen).absolute().size_0())
    }

    /// `on_key` gets each key first, and says whether it took it (`WizardPopup.registerAction`).
    pub fn with_on_key(mut self, on_key: impl Fn(&gpui::Keystroke, &mut App) -> bool + 'static) -> Self {
        self.on_key = Some(std::rc::Rc::new(on_key));
        self
    }

    /// `on_mouse_move` hears of each move of the mouse over the popup, with its place on the screen, as a listener of all of
    /// IntelliJ's windows does (`Toolkit.addAWTEventListener`).
    pub fn with_on_mouse_move(mut self, on_mouse_move: impl Fn(Point<Pixels>, &mut App) + 'static) -> Self {
        self.on_mouse_move = Some(std::rc::Rc::new(on_mouse_move));
        self
    }

    fn render_mouse_listener(&self) -> Option<impl IntoElement + use<>> {
        self.on_mouse_move.clone().map(crate::popup_window::mouse_listener)
    }

    /// A right click shows `row_menu` for the selected row.
    pub fn with_row_menu(mut self, row_menu: RowMenu) -> Self {
        self.row_menu = Some(row_menu);
        self
    }

    /// `PopupHandler.invokePopup`: what is chosen there closes this popup too, which loses the focus to it.
    fn show_row_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((menu, id)) = self.row_menu.clone().zip(self.selected_id()) else { return };
        let entries = (menu.entries)(&id, cx);
        let show = move |this: &mut Self, entries, window: &mut Window, cx: &mut Context<Self>| {
            let choose = move |_: &mut Self, action: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                cx.emit(ListPopupEvent::Dismissed);
                let (menu, id) = (menu.clone(), id.clone());
                cx.defer(move |cx| (menu.choose)(id, action, cx));
            };
            crate::popup_menu::ContextMenu::show(this, |this| &mut this.context_menu, entries, position, choose, window, cx);
        };
        crate::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, entries, position, show, window, cx);
    }

    pub fn selected_id(&self) -> Option<SharedString> {
        match self.entries.get(self.selected?)? {
            ListEntry::Item(item) => Some(item.id.clone()),
            _ => None,
        }
    }

    /// Whether it closes because another window has taken the focus.
    pub fn is_left(&self) -> bool {
        self.left
    }

    /// Where its window is on the screen, once it has one.
    pub fn screen_bounds(&self) -> Option<gpui::Bounds<Pixels>> {
        self.screen_bounds
    }

    /// Items with a next step show it as the mouse rests on them (`setShowSubmenuOnHover`).
    pub fn with_steps_on_hover(mut self) -> Self {
        self.mouse.shows_steps = true;
        self
    }

    /// `ListPopupStep.getDefaultOptionIndex`: the item selected at first, scrolled to
    /// (`ListPopupImpl.selectFirstSelectableItem`).
    pub fn select_initially(&mut self, id: &str, cx: &App) {
        if let Some(index) = self.entries.iter().position(|entry| matches!(entry, ListEntry::Item(item) if item.enabled && item.id == id)) {
            self.selected = Some(index);
            self.ensure_visible(index, 0, cx);
        }
    }

    /// Selects an item as a `BasicComboPopup` does on opening (`JList.ensureIndexIsVisible`), `from` where the list was when
    /// it last closed: just into view from there. At first the list has no height yet, which puts the item at its top.
    pub fn select_from(&mut self, id: &str, from: Option<f32>, cx: &App) {
        let Some(index) = self.entries.iter().position(|entry| matches!(entry, ListEntry::Item(item) if item.id == id)) else { return };
        self.selected = Some(index);
        let cells = self.cells(cx);
        let Some(row) = cells.iter().position(|(item, ..)| *item == index) else { return };
        if from.is_some() {
            return self.show_rows(row, row, cx);
        }
        let end = cells.last().map_or(0., |(_, top, height)| top + height) + self.bottom_inset();
        let offset = (cells[row].1 - self.top_inset()).min(end - self.list_height(cx)).max(0.);
        self.scroll.set_offset(point(px(0.), px(-offset)));
    }

    /// How far the list is scrolled.
    pub fn scrolled(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    pub fn scroll_to(&mut self, offset: f32) {
        self.scroll.set_offset(point(px(0.), px(-offset)));
    }

    /// Shows the list with no row selected.
    pub fn select_nothing(&mut self) {
        self.selected = None;
    }

    /// The list's inset above its first row (`PopupUtil.getListInsets`): none below a title, nor in a
    /// combo box's list below the speed search's field (`ComboBoxPopup.configureList`).
    fn top_inset(&self) -> f32 {
        if self.title.is_some() || self.style.flat || self.style.combo_box && self.is_searching() { 0. } else { self.border(BOTTOM_INSET) }
    }

    fn bottom_inset(&self) -> f32 {
        if self.style.flat { 0. } else { self.border(BOTTOM_INSET) }
    }

    /// The list's border where it has one of its own, else the usual inset.
    fn border(&self, usual: f32) -> f32 {
        self.style.cells.map_or(usual, |cells| cells.border)
    }

    /// How far a row's selection is from the list's sides.
    fn selection_inset(&self) -> f32 {
        if self.style.flat { 0. } else { self.border(SELECTION_INSET) }
    }

    fn selection_radius(&self) -> f32 {
        if self.style.flat { 0. } else { SELECTION_ARC / 2. }
    }

    /// Where a row's content starts.
    fn content_x(&self) -> f32 {
        if self.style.colored_cells {
            return COLORED_CELL_PADDING;
        }
        if self.style.flat {
            return FLAT_INSET;
        }
        let own = if self.style.colored_rows { COLORED_ROW_INSET } else { 0. };
        self.style.cells.map_or(SELECTION_INSET + INNER_INSET + own, |cells| cells.border + cells.ipad)
    }

    /// The list's cells: each item's row with the separator above it, as (top, height) in the
    /// list, its insets included.
    fn cells(&self, cx: &App) -> Vec<(usize, f32, f32)> {
        let mut y = self.top_inset();
        let mut top = y;
        let mut cells = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            y += self.entry_height(index, cx);
            if matches!(entry, ListEntry::Item(_)) {
                cells.push((index, top, y - top));
                top = y;
            }
        }
        cells
    }

    /// Selects the item under a point in the list, given in the popup's coordinates, and returns whether the list is there
    /// (`BasicComboPopup.updateListBoxSelectionForEvent`, for a mouse button held since before the popup opened).
    pub fn select_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let area = self.scroll.bounds();
        if !area.contains(&position) {
            return false;
        }
        let y = f32::from(position.y - area.top() - self.scroll.offset().y);
        if let Some(&(index, ..)) = self.cells(cx).iter().find(|(_, top, height)| (*top..top + height).contains(&y)) {
            self.set_selected(index, cx);
        }
        true
    }

    /// The scroll pane's height (`JBViewport.getPreferredScrollableViewportSize`): the whole list,
    /// or its first `max_rows` cells, half a cell more to show that there are others, and the
    /// bottom inset.
    fn list_height(&self, cx: &App) -> f32 {
        let cells = self.cells(cx);
        if let Some(height) = self.style.empty_height.filter(|_| cells.is_empty()) {
            return self.top_inset() + height + self.bottom_inset();
        }
        if cells.is_empty() {
            let row_height = row_height(cx);
            return self.top_inset() + row_height * NO_ROWS_COUNT + (row_height / 2.).floor() + self.bottom_inset();
        }
        let max = self.max_rows();
        let last = cells.get(max.min(cells.len()).wrapping_sub(1));
        let bottom = match last {
            Some(&(_, top, height)) if cells.len() > max => top + height + if self.style.whole_rows { 0. } else { (height / 2.).floor() },
            _ => {
                let top = self.top_inset();
                top + (0..self.entries.len()).map(|index| self.entry_height(index, cx)).sum::<f32>()
            }
        };
        bottom + self.bottom_inset()
    }

    /// Whether the list is taller than its scroll pane.
    fn scrolls(&self) -> bool {
        self.entries.iter().filter(|entry| matches!(entry, ListEntry::Item(_))).count() > self.max_rows()
    }

    fn max_rows(&self) -> usize {
        self.style.max_rows.unwrap_or(if self.style.chooser { CHOOSER_ROW_COUNT } else { DEFAULT_MAX_ROW_COUNT })
    }

    /// The cells in view (`JList.getFirstVisibleIndex` to `getLastVisibleIndex`), counted.
    fn visible_rows(&self, cx: &App) -> usize {
        let (offset, viewport) = self.viewport(cx);
        self.cells(cx).iter().filter(|(_, top, height)| top + height > offset && *top < offset + viewport).count()
    }

    /// The scroll pane's position and height, its preferred one before it is laid out.
    fn viewport(&self, cx: &App) -> (f32, f32) {
        let shown = f32::from(self.scroll.bounds().size.height);
        (-f32::from(self.scroll.offset().y), if shown > 0. { shown } else { self.list_height(cx) })
    }

    /// `ScrollingUtil.ensureIndexIsVisible`: scrolls the item into view with the rows around it:
    /// `ROW_PADDING` more in the direction moved, or without one as many as are in view.
    fn ensure_visible(&self, index: usize, direction: i32, cx: &App) {
        let cells = self.cells(cx);
        let Some(row) = cells.iter().position(|(item, ..)| *item == index) else { return };
        let (first, last) = match direction {
            0 => {
                let visible = self.visible_rows(cx).max(1);
                let first = row as isize - (visible as isize - 1) / ROW_PADDING as isize;
                (first.max(0) as usize, (first + visible as isize - 1).max(0) as usize)
            }
            ..0 => (row.saturating_sub(ROW_PADDING), row),
            _ => (row, row + ROW_PADDING),
        };
        self.show_rows(first, last, cx);
    }

    /// `JList.scrollRectToVisible` for the cells from `first` to `last`.
    fn show_rows(&self, first: usize, last: usize, cx: &App) {
        let cells = self.cells(cx);
        let Some(end) = cells.len().checked_sub(1) else { return };
        let (_, top, _) = cells[first.min(end)];
        let (_, last_top, last_height) = cells[last.min(end)];
        let (offset, viewport) = self.viewport(cx);
        let (above, below) = (top - offset, last_top + last_height - offset - viewport);
        // `JViewport.positionAdjustment`: nothing when the rows are all in view or fill it, else
        // the nearer edges meet, or the farther ones for rows taller than the view.
        let fits = last_top + last_height - top <= viewport;
        let delta = match (above < 0., below > 0.) {
            (true, false) => {
                if fits {
                    above
                } else {
                    below
                }
            }
            (false, true) => {
                if fits {
                    below
                } else {
                    above
                }
            }
            _ => return,
        };
        self.scroll.set_offset(point(px(0.), px(-(offset + delta))));
    }

    /// Moves the selection to an item, scrolling to it as moving in `direction` does.
    fn move_to(&mut self, index: usize, direction: i32, cx: &mut Context<Self>) {
        self.set_selected(index, cx);
        self.ensure_visible(index, direction, cx);
        cx.notify();
    }

    /// The items that can be selected.
    fn selectable(&self) -> Vec<usize> {
        let items = self.entries.iter().enumerate();
        items.filter(|(_, entry)| matches!(entry, ListEntry::Item(item) if item.enabled)).map(|(index, _)| index).collect()
    }

    /// Home and End (`ScrollingUtil.moveHome`, `moveEnd`) and the page keys (`movePageUp`,
    /// `movePageDown`): the first or last item, or one a view less a row away.
    fn jump(&mut self, key: &str, cx: &mut Context<Self>) {
        let selectable = self.selectable();
        let Some(end) = selectable.len().checked_sub(1) else { return };
        let position = self.selected.and_then(|selected| selectable.iter().position(|&index| index == selected)).unwrap_or(0);
        let visible = self.visible_rows(cx).max(1);
        let page = visible - 1;
        let (offset, _) = self.viewport(cx);
        let first = self.cells(cx).iter().take_while(|(_, top, height)| top + height <= offset).count();
        // The page keys move the view a page first.
        let (to, view) = match key {
            "home" => (0, None),
            "end" => (end, None),
            "pageup" => (position.saturating_sub(page), Some(first.saturating_sub(page))),
            _ => ((position + page).min(end), Some(first + page)),
        };
        if let Some(top) = view {
            self.show_rows(top, top + page, cx);
        }
        let index = selectable[to];
        self.set_selected(index, cx);
        // `JList.ensureIndexIsVisible`: the item alone.
        if let Some(row) = self.cells(cx).iter().position(|(item, ..)| *item == index) {
            self.show_rows(row, row, cx);
        }
        cx.notify();
    }

    /// The list in its scroll pane, filling the popup's rest.
    fn list_pane(&self, rows: Vec<gpui::AnyElement>, cx: &mut Context<Self>) -> gpui::Div {
        let content = div()
            .id("list-popup-scroll")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(div().pt(px(self.top_inset())).pb(px(self.bottom_inset())).children(rows));
        let pane = if self.scrolls() {
            crate::scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx)
        } else {
            div().relative().child(content)
        };
        div().relative().flex_1().min_h_0().w_full().child(self.listener(cx)).child(pane.size_full())
    }

    /// `ListExpandableItemsHandler`'s listeners, of the selection, the rows and the focus.
    fn expandable_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.style.width.is_none() {
            return;
        }
        let focused = self.focus_handle(cx).is_focused(window) && window.is_window_active();
        self.expandable.focus_changed(focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        let seen = (self.selected, self.entries.len());
        if std::mem::replace(&mut self.expandable_seen, seen) != seen {
            self.expandable.selection_change(
                self.selected,
                false,
                focused,
                |this| &mut this.expandable,
                Self::expanded_details,
                window,
                cx,
            );
        }
    }

    /// `ListExpandableItemsHandler.getCellRendererAndBounds`: the row's renderer at its preferred
    /// width, whose selection's end the hint follows (`SelectablePanel`).
    fn expanded_details(
        &mut self,
        index: &usize,
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::expandable_items::ExpandableDetails> {
        let Some(ListEntry::Item(item)) = self.entries.get(*index) else { return None };
        if item.custom.is_some() {
            return None;
        }
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size;
        let text_x = SELECTION_INSET + INNER_INSET + self.icon_room(item, cx) + self.mnemonic_room(window, cx);
        let text_width = f32::from(java_string_width(&item.text, &font, font_size, window));
        let selected = self.selected == Some(*index) && item.enabled;
        let list = self.background(cx);
        let background = if selected { theme.color_or("List.selectionBackground", 0x2A4371) } else { list };
        let color =
            if item.enabled { theme.color_or("List.foreground", 0xD1D3D9) } else { theme.color_or("Label.disabledForeground", 0x4C4F56) };
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
        let top = metrics.top_for_baseline(metrics.label_baseline(0, row_height(cx) as i32));
        let line_height = metrics.line_height();
        let item_text = item.text.clone();
        let painter: crate::expandable_items::ItemPainter = std::rc::Rc::new(move |_, _| {
            div()
                .size_full()
                .relative()
                .font(font.clone())
                .text_size(font_size)
                .child(
                    div()
                        .absolute()
                        .left(px(text_x))
                        .top(top)
                        .line_height(line_height)
                        .whitespace_nowrap()
                        .text_color(color)
                        .child(item_text.clone()),
                )
                .into_any_element()
        });
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(text_x + text_width + INNER_INSET + SELECTION_INSET), bounds.size.height)),
            visible_right: bounds.right(),
            arc: if selected { SELECTION_ARC } else { 0. },
            inset_right: SELECTION_INSET,
            border: crate::expandable_items::BORDER,
        };
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    /// The list's background (`PopupUtil.applyNewUIBackground`).
    fn background(&self, cx: &App) -> gpui::Hsla {
        self.style.background.unwrap_or_else(|| cx.theme().color_chain(&["Popup.background", "List.background"], 0x26282C))
    }

    fn set_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.selected == Some(index) {
            return;
        }
        self.selected = Some(index);
        self.selected_button = None;
        self.tell_selected(cx);
        cx.notify();
    }

    fn select_button(&mut self, button: Option<usize>, cx: &mut Context<Self>) {
        if self.selected_button != button {
            self.selected_button = button;
            cx.notify();
        }
    }

    /// Right and Left on a row with buttons (`nextExtendedButton`, `prevExtendedButton`): whether
    /// there was one to go to.
    fn step_button(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(ListEntry::Item(item)) = self.selected.and_then(|index| self.entries.get(index)) else { return false };
        let next = match (self.selected_button, forward) {
            (None, true) => Some(0),
            (Some(button), true) => Some(button + 1),
            (Some(button), false) => button.checked_sub(1),
            (None, false) => return false,
        };
        if next.is_some_and(|next| next >= item.buttons.len()) {
            return false;
        }
        // A single button for the row's other actions shows them at once.
        let shows_more = forward && matches!(item.buttons.as_slice(), [button] if button.is_more());
        self.select_button(next, cx);
        if let (Some(index), true) = (self.selected, shows_more) {
            self.choose(index, None, cx);
        }
        true
    }

    fn tell_selected(&self, cx: &mut Context<Self>) {
        if let (Some(on_select), Some(id)) = (self.on_select.clone(), self.selected_id()) {
            cx.defer(move |cx| on_select(&id, cx));
        }
    }

    /// `ActionStepBuilder.appendAction`'s number for the item at `index`: 1 to 9 for the first
    /// nine items, 0 for the tenth, then letters or none. It keeps it while the speed search leaves others out.
    fn mnemonic(&self, index: usize) -> Option<char> {
        if self.style.numbering == Numbering::None {
            return None;
        }
        let items_before = |entries: &[ListEntry]| entries.iter().filter(|entry| matches!(entry, ListEntry::Item(_))).count();
        let row = items_before(&self.entries[..index]);
        let place = self.speed_search.as_ref().and_then(|search| Some(items_before(&search.all[..*search.shown.get(row)?])));
        let position = place.unwrap_or(row);
        match position {
            0..=8 => char::from_digit(position as u32 + 1, 10),
            9 => Some('0'),
            10..=35 if self.style.numbering == Numbering::DigitsAndLetters => Some((b'A' + (position - 10) as u8) as char),
            _ => None,
        }
    }

    /// `MnemonicsSearch.processKeyEvent`: a typed letter or digit that is the number or mnemonic of an item chooses it, before the speed
    /// search takes it and only while that is empty. Returns whether it is an item's, also of one that can't be chosen
    /// (`ListPopupImpl.onSelectByMnemonic`).
    fn mnemonic_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let modifiers = keystroke.modifiers;
        let is_searching = self.pattern().is_some_and(|pattern| !pattern.trim().is_empty());
        if is_searching || modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        let mut signs = keystroke.key_char.as_deref().unwrap_or(&keystroke.key).chars();
        let (Some(sign), None) = (signs.next(), signs.next()) else { return false };
        let has_it = |index: &usize| match &self.entries[*index] {
            ListEntry::Item(item) => self.mnemonic(*index).or(item.mnemonic).is_some_and(|its| its.to_lowercase().eq(sign.to_lowercase())),
            _ => false,
        };
        // The last one of two with the same.
        let Some(index) = (0..self.entries.len()).rev().filter(|_| sign.is_alphanumeric()).find(has_it) else { return false };
        if matches!(&self.entries[index], ListEntry::Item(item) if item.enabled) {
            self.set_selected(index, cx);
            self.choose(index, None, cx);
        }
        true
    }

    /// The number column's width (`PopupListElementRenderer`'s New UI mnemonic label): an "W"
    /// wide, with 4 before it and `ActionsList.mnemonicsInsets` (8 after).
    fn mnemonic_room(&self, window: &Window, cx: &App) -> f32 {
        if self.style.numbering == Numbering::None {
            return 0.;
        }
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        f32::from(java_string_width("W", &font, theme.ui_font_size, window)) + MNEMONIC_LEFT + MNEMONIC_RIGHT
    }

    pub fn size_for_window(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let border = 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
        let size = self.size(window, cx);
        gpui::size(size.width + border, size.height + border)
    }

    /// The height of the field that shows the pattern, while there is one.
    fn pattern_height(&self, cx: &App) -> f32 {
        match self.pattern() {
            Some(_) if self.style.cells.is_some() => crate::form::field_height(cx),
            Some(_) if self.style.chooser => chooser_field_height(cx),
            Some(_) => search_geometry(cx).2,
            None => 0.,
        }
    }

    /// Its width: it is a `SearchTextField`, 15 columns wide.
    fn pattern_width(&self, window: &Window, cx: &App) -> f32 {
        if self.pattern().is_some() { crate::form::field_width(15, window, cx) } else { 0. }
    }

    /// The pattern the speed search holds, if any.
    fn pattern(&self) -> Option<&str> {
        self.speed_search.as_ref().map(|search| search.pattern.as_str()).filter(|pattern| !pattern.is_empty())
    }

    /// Where the selected item's next step shows, from the popup's top (`showNextStepPopup`):
    /// the item's cell (which holds the separator above it, `indexToLocation`), lower by a
    /// `SeparatorWithText`'s height less 1 when a separator is above it.
    pub fn selected_step_y(&self, cx: &App) -> Option<f32> {
        let selected = self.selected?;
        let row_top = self.selected_row_top(cx)?;
        match selected.checked_sub(1).and_then(|index| self.entries.get(index)) {
            Some(ListEntry::Separator) => Some(row_top - self.separator_height() + separator_with_text_height(None, cx) - 1.),
            Some(ListEntry::Header(text)) => {
                Some(row_top - header_height(selected == 1, cx) + separator_with_text_height(Some(text), cx) - 1.)
            }
            _ => Some(row_top),
        }
    }

    /// The selected row's top in the popup (`getCellBounds`), where its next step shows.
    pub fn selected_row_top(&self, cx: &App) -> Option<f32> {
        let selected = self.selected?;
        let header = if self.title.is_some() { TitlePanel::height(cx) } else { BOTTOM_INSET };
        let before: f32 = (0..selected).map(|index| self.entry_height(index, cx)).sum();
        Some(header + before + f32::from(self.scroll.offset().y))
    }

    /// `AbstractPopup.init`'s `InplaceButton` with the pin callback.
    fn render_pin(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = crate::popup_menu::ActionTexts::message("messages.IdeBundle", "show.in.find.window.button.name", &[], cx);
        let this = cx.weak_entity();
        let button = TitlePanel::icon_button("list-popup-pin", "expui/general/openInToolWindow.svg", name.unwrap_or_default(), cx);
        button.on_click(move |_, _, cx| {
            this.update(cx, |_, cx| cx.emit(ListPopupEvent::Chosen(PIN.into()))).ok();
        })
    }

    /// A selected row's buttons (`createExtraButton`), each with its own look under the mouse, after
    /// a line (`createButtonsSeparator`).
    fn render_buttons(
        &self,
        buttons: &[InlineButton],
        icon_size: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let line = theme.color_chain(&["List.Button.separatorColor", "Popup.background"], 0x26282C);
        let hover = theme.color_or("List.Button.hoverBackground", 0x393B40);
        let inset = theme.int("List.Button.separatorInset", 4) as f32;
        let width = button_width(cx);
        let active = self.selected_button;
        let buttons: Vec<_> = buttons
            .iter()
            .enumerate()
            .map(|(index, button)| {
                let id = ("list-popup-button", index);
                let shown = div()
                    .id(id)
                    .w(px(width))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active == Some(index), |button| button.rounded(px(SELECTION_ARC / 2.)).bg(hover))
                    .child(icon(button.icon.clone()).size(px(icon_size)));
                crate::help_tooltip::HelpTooltip::new(button.text.clone()).install_on(shown, id, window, cx)
            })
            .collect();
        div()
            .absolute()
            .top_0()
            .right(px(SELECTION_INSET))
            .h_full()
            .flex()
            .child(div().w(px(1.)).mx(px(1.)).my(px(inset)).bg(line))
            .children(buttons)
    }

    /// The popup stays open for its toggles as the option says (`ActionGroupPopup.handleSelect`).
    pub fn set_toggles(&mut self, toggles: Toggles<ListEntry>) {
        self.toggles = Some(toggles);
    }

    /// The selected toggle, in a popup that stays open for them, and whether it is on.
    fn selected_toggle(&self) -> Option<(&ListItem, bool)> {
        match self.entries.get(self.selected?) {
            Some(ListEntry::Item(item)) if item.toggle && item.enabled && self.toggles.is_some() => {
                Some((item, item.icon.as_deref() == Some(CHECKMARK)))
            }
            _ => None,
        }
    }

    /// `ActionGroupPopup.handleRightOrLeftKeyPressed`: Right turns the selected toggle on, Left turns it off; false for
    /// another item.
    fn turn(&mut self, on: bool, cx: &mut Context<Self>) -> bool {
        let Some((item, is_on)) = self.selected_toggle().filter(|(item, _)| KeepPopup::of(&item.id, true) != KeepPopup::Never) else {
            return false;
        };
        if on != is_on
            && let Some(toggles) = &self.toggles
        {
            crate::popup_menu::ActionListener::before(&item.id, Some(item.text.clone()), cx);
            toggles.perform(item.id.clone(), Self::update_items, cx);
        }
        true
    }

    /// `ActionGroupPopup.handleToggleAction`: Space performs the selected toggle.
    fn toggle_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((item, _)) = self.selected_toggle() else { return false };
        if let Some(toggles) = &self.toggles {
            crate::popup_menu::ActionListener::before(&item.id, Some(item.text.clone()), cx);
            toggles.perform(item.id.clone(), Self::update_items, cx);
        }
        true
    }

    /// `clicked` has the modifiers of a click; none for a key.
    fn choose(&mut self, index: usize, clicked: Option<gpui::Modifiers>, cx: &mut Context<Self>) {
        if clicked.is_none() {
            CHOSEN_AT.set(None);
        }
        self.cancel_step_timer();
        if let Some(ListEntry::Item(item)) = self.entries.get(index)
            && item.enabled
        {
            let button = self.selected_button.filter(|_| self.selected == Some(index)).and_then(|button| item.buttons.get(button));
            if button.is_none() {
                crate::popup_menu::ActionListener::before(&item.id, Some(item.text.clone()), cx);
            }
            if button.is_none()
                && let Some(toggles) = &self.toggles
                && KeepPopup::of(&item.id, item.toggle).stays(clicked, cx)
            {
                return toggles.perform(item.id.clone(), Self::update_items, cx);
            }
            cx.emit(match button {
                Some(button) if button.opens_step => ListPopupEvent::Step(item.id.clone()),
                Some(button) if button.is_more() => ListPopupEvent::More(button.more.clone()),
                Some(button) => ListPopupEvent::Chosen(button.id.clone()),
                None => ListPopupEvent::Chosen(item.id.clone()),
            });
        }
    }

    /// `handleSelect` without the final choice: the selected row's next step.
    fn ask_for_step(&mut self, cx: &mut Context<Self>) {
        self.cancel_step_timer();
        if let Some(ListEntry::Item(item)) = self.selected.and_then(|index| self.entries.get(index))
            && item.enabled
        {
            let id = item.id.clone();
            cx.emit(if item.has_step_button() { ListPopupEvent::Step(id) } else { ListPopupEvent::Chosen(id) });
        }
    }

    /// The next selectable row down or up, wrapping (`ListScrollingUtil.moveDown`/`moveUp`).
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let selectable = self.selectable();
        if selectable.is_empty() {
            return;
        }
        let position = self.selected.and_then(|selected| selectable.iter().position(|&i| i == selected));
        let next = match (position, down) {
            (None, true) => 0,
            (None, false) => selectable.len() - 1,
            (Some(p), true) => (p + 1) % selectable.len(),
            (Some(p), false) => (p + selectable.len() - 1) % selectable.len(),
        };
        self.move_to(selectable[next], if down { 1 } else { -1 }, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.key(&event.keystroke, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Whether the speed search holds a pattern (`SpeedSearch.isHoldingFilter`).
    pub fn is_searching(&self) -> bool {
        self.pattern().is_some()
    }

    /// `SpeedSearch.processKeyEvent`: a typed character extends the pattern, Backspace shortens it, and Escape clears it before it
    /// closes the popup (`goBack`). The clipboard's text is typed too (`replacePasteAction`).
    fn search_key(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut pattern) = self.speed_search.as_ref().map(|search| search.pattern.clone()) else { return false };
        let is_holding = !pattern.is_empty();
        if is_holding && crate::popup_menu::ActionKeystrokes::matches("EditorDeleteToWordStart", keystroke, cx) {
            pattern.truncate(pattern.trim_end_matches(|c: char| !c.is_whitespace()).len());
        } else if is_holding && keystroke.key == "backspace" {
            pattern.pop();
        } else if is_holding && keystroke.key == "escape" {
            pattern.clear();
        } else if is_paste(keystroke, cx) {
            pattern.push_str(&crate::clipboard::read(cx).unwrap_or_default());
        } else if let Some(text) = crate::speed_search::typed(keystroke).filter(|text| {
            text.chars().all(|c| crate::speed_search::starts_search(c) || is_holding && crate::speed_search::PUNCTUATION_MARKS.contains(c))
        }) {
            pattern.push_str(text);
        } else {
            return false;
        }
        self.set_pattern(pattern, window, cx);
        true
    }

    /// `ActionShortcutDelegate`: the item whose action has the shortcut.
    fn with_shortcut(&self, keystroke: &gpui::Keystroke, cx: &App) -> Option<usize> {
        let has_it = |entry: &ListEntry| matches!(entry, ListEntry::Item(item) if item.enabled && crate::popup_menu::ActionKeystrokes::matches(&item.id, keystroke, cx));
        self.entries.iter().position(has_it)
    }

    /// `ScrollingUtil.installActions`: the editor's shortcuts for the same moves.
    fn scrolling_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        const MOVES: [(&str, &str); 6] = [
            ("EditorDown", "down"),
            ("EditorUp", "up"),
            ("EditorPageUp", "pageup"),
            ("EditorPageDown", "pagedown"),
            ("EditorLineStart", "home"),
            ("EditorLineEnd", "end"),
        ];
        let is_its = |(id, _): &&(&str, &str)| crate::popup_menu::ActionKeystrokes::matches(id, keystroke, cx);
        match MOVES.iter().find(is_its) {
            Some((_, "down")) => self.step(true, cx),
            Some((_, "up")) => self.step(false, cx),
            Some((_, key)) => self.jump(key, cx),
            None => return false,
        }
        true
    }

    /// Handles a key, its own or one its owner keeps the focus for (`PopupDispatcher`); whether it
    /// took it.
    pub fn key(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.on_key.clone().is_some_and(|on_key| on_key(keystroke, cx)) {
            return true;
        }
        if self.style.choosing_action.is_some_and(|id| crate::popup_menu::ActionKeystrokes::matches(id, keystroke, cx)) {
            if let Some(index) = self.selected {
                self.choose(index, None, cx);
            }
            return true;
        }
        if keystroke.key == "escape" && keystroke.modifiers == gpui::Modifiers::shift() {
            // `disposeAll`, which a pattern goes before.
            if self.is_searching() {
                self.set_pattern(String::new(), window, cx);
            } else {
                self.closes_all = true;
                cx.emit(ListPopupEvent::Dismissed);
            }
            return true;
        }
        if self.mnemonic_key(keystroke, cx) || self.search_key(keystroke, window, cx) {
            return true;
        }
        match keystroke.key.as_str() {
            "down" if !keystroke.modifiers.modified() => self.step(true, cx),
            "up" if !keystroke.modifiers.modified() => self.step(false, cx),
            key @ ("home" | "end" | "pageup" | "pagedown") if !keystroke.modifiers.modified() => self.jump(key, cx),
            // `handleSelection1` is Enter's alone.
            "enter" if !keystroke.modifiers.modified() => {
                if let Some(index) = self.selected {
                    self.choose(index, None, cx);
                }
            }
            "right" if self.turn(true, cx) => {}
            "left" if self.turn(false, cx) => {}
            "space" if !keystroke.modifiers.modified() && self.toggle_selected(cx) => {}
            "escape" => cx.emit(ListPopupEvent::Dismissed),
            "right" if self.step_button(true, cx) => {}
            "left" if self.step_button(false, cx) => {}
            // `WizardPopup`'s Right: the selected item's next step.
            "right"
                if self
                    .selected
                    .and_then(|index| self.entries.get(index))
                    .is_some_and(|entry| matches!(entry, ListEntry::Item(item) if item.submenu)) =>
            {
                CHOSEN_AT.set(None);
                self.ask_for_step(cx);
            }
            // `WizardPopup.goBack`.
            "left" if self.style.nested => cx.emit(ListPopupEvent::Dismissed),
            _ => {
                let Some(index) = self.with_shortcut(keystroke, cx) else {
                    return self.scrolling_key(keystroke, cx);
                };
                self.set_selected(index, cx);
                self.choose(index, None, cx);
            }
        }
        true
    }

    /// How large the rows' icons are (`calcMaxIconSize`): as the largest, which is one with a badge.
    fn icon_size(&self, cx: &App) -> f32 {
        let badged = self.entries.iter().any(|entry| matches!(entry, ListEntry::Item(item) if item.badge.is_some()));
        if badged { crate::icon::badged_size(gpui::size(px(ICON_SIZE), px(ICON_SIZE)), cx).width.into() } else { ICON_SIZE }
    }

    /// The room an item's icon takes: its size and gap when any item has one
    /// (`ActionStepBuilder`'s empty icon of the widest), else none.
    fn icon_room(&self, item: &ListItem, cx: &App) -> f32 {
        if self.style.colored_cells {
            // `SimpleColoredComponent.doPaintText`: the insets of `ComboBoxPopup`'s border around the renderer come after the icon.
            let icon = if item.icon.is_some() { ICON_SIZE + crate::colored_text::ICON_TEXT_GAP } else { 0. };
            return icon + crate::colored_text::TEXT_BORDER + FLAT_INSET;
        }
        if self.style.combo_box {
            return if item.icon.is_some() { ICON_SIZE + lcr_row::GAP } else { 0. };
        }
        if self.style.own_icon_room || self.style.cells.is_some() {
            let border = if self.style.cells.is_some() { crate::colored_text::TEXT_BORDER } else { 0. };
            return border + if item.icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        }
        // An item with an icon only while selected keeps its room too (an `EmptyIcon`).
        let any = self
            .entries
            .iter()
            .any(|entry| matches!(entry, ListEntry::Item(item) if item.icon.is_some() || item.selected_icon.is_some() || item.toggle));
        let slot = self.style.sized_icons.map_or_else(|| self.icon_size(cx), |(slot, _)| slot);
        if let Some(renderer) = self.style.colored_renderer {
            let icon = if any || !renderer.icon_when_any { slot } else { 0. };
            return icon + renderer.icon_gap + crate::colored_text::TEXT_BORDER;
        }
        let gap = if self.style.grouped_renderer { GROUPED_ICON_GAP } else { ICON_GAP };
        let gap = gap + if self.style.bordered_icons { GROUPED_ICON_GAP } else { 0. };
        if any { slot + gap } else { self.style.empty_icon.map_or(0., |empty| empty + gap) }
    }

    /// Where the items' columns start from the renderer's left (`OptionListCellRenderer`): the
    /// longest text by its characters, and the renderer's gap.
    fn column_x(&self, window: &Window, cx: &App) -> Option<f32> {
        let renderer = self.style.colored_renderer?;
        let longest = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ListEntry::Item(item) if item.column.is_some() => Some(&item.text),
                _ => None,
            })
            .max_by_key(|text| text.chars().count())?;
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        Some(f32::from(java_string_width(longest, &font, theme.ui_font_size, window)) + renderer.column_gap)
    }

    /// Replaces the items, keeping the selection where it was.
    pub fn set_entries(&mut self, entries: Vec<ListEntry>, cx: &mut Context<Self>) {
        let selected = self.selected_id();
        self.entries = tidy(entries);
        if let Some(search) = &mut self.speed_search {
            search.all = self.entries.clone();
            self.refilter();
        }
        let is_selected = |entry: &ListEntry| matches!(entry, ListEntry::Item(item) if Some(&item.id) == selected.as_ref());
        self.selected = self.entries.iter().position(is_selected).or(self.selected.filter(|&index| index < self.entries.len()));
        cx.notify();
    }

    /// The items as they are after one of them was performed: the popup keeps those it was opened with, and one that `entries`
    /// doesn't have any more can't be chosen (`ActionPopupStep.updateStepItems`). It stays as wide as it is.
    fn update_items(&mut self, entries: Vec<ListEntry>, cx: &mut Context<Self>) {
        let update = |shown: &mut ListEntry| {
            let ListEntry::Item(item) = shown else { return };
            match entries.iter().find(|entry| matches!(entry, ListEntry::Item(now) if now.id == item.id)) {
                Some(now) => *shown = now.clone(),
                None => item.enabled = false,
            }
        };
        self.entries.iter_mut().for_each(update);
        self.style.min_width = self.style.min_width.max(self.drawn_width);
        if let Some(search) = &mut self.speed_search {
            search.all.iter_mut().for_each(update);
        }
        cx.notify();
    }

    /// Other items with none selected, in a popup that stays as tall as it is (the model of a `BasicComboPopup`'s list changed).
    pub fn replace_entries(&mut self, entries: Vec<ListEntry>, cx: &mut Context<Self>) {
        self.style.min_height = self.list_height(cx).max(self.style.min_height);
        self.entries = tidy(entries);
        self.selected = None;
        cx.notify();
    }

    fn separator_height(&self) -> f32 {
        if self.style.plain_separators {
            return 1.;
        }
        SEPARATOR_HEIGHT + 2. * self.style.separator_border.0
    }

    /// The height of the entry at `index`.
    fn entry_height(&self, index: usize, cx: &App) -> f32 {
        match &self.entries[index] {
            ListEntry::Separator => self.separator_height(),
            ListEntry::Header(_) => header_height(index == 0, cx),
            ListEntry::Item(item) => item.custom.as_ref().map_or_else(|| row_height(cx), |custom| custom.height),
        }
    }

    /// The height of its title, if it has one.
    pub fn title_height(&self, cx: &App) -> f32 {
        if self.title.is_some() { TitlePanel::height(cx) } else { 0. }
    }

    fn empty_text(&self) -> &'static str {
        // `ListWithFilter`'s `message.noMatchesFound`.
        if self.style.empty_height.is_some() {
            return "";
        }
        let usual = if self.style.chooser { "No matches found" } else { crate::status_text::NOTHING_TO_SHOW };
        self.style.empty_text.unwrap_or(usual)
    }

    /// The popup's size: the widest of the title and the rows, the header, the rows and the
    /// bottom inset (`pack`).
    fn size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        if let Some(size) = self.speed_search.as_ref().and_then(|search| search.size) {
            return size;
        }
        if let Some(size) = self.unfiltered_size.filter(|_| self.search.as_ref().is_some_and(|field| !field.read(cx).text().is_empty())) {
            return size;
        }
        if let Some(size) = self.style.size {
            return size.map(|side| side - 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx)));
        }
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let width_of = |text: &str, font: &gpui::Font| f32::from(java_string_width(text, font, size, window));
        let column_x = self.column_x(window, cx);
        // A colored renderer keeps its border at the right too.
        let right_border = if self.style.colored_renderer.is_some() { crate::colored_text::TEXT_BORDER } else { 0. };
        let rows = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ListEntry::Item(ListItem { custom: Some(custom), .. }) => Some(custom.width),
                ListEntry::Header(text) => Some(header_width(text, window, cx)),
                ListEntry::Item(item) => {
                    let text = match (&item.column, column_x) {
                        // `SimpleColoredComponent.computePreferredSize` rounds its width up.
                        (Some(column), Some(column_x)) => {
                            column_x + crate::text_metrics::java_text_width(column, &font, size, window).ceil()
                        }
                        _ if item.font.as_ref().is_some_and(|font| !font.counts) => 0.,
                        _ if self.style.combo_box || self.style.cells.is_some() => {
                            let own = item.font.as_ref();
                            let (font, size) = (own.map_or(&font, |own| &own.font), own.and_then(|own| own.size).unwrap_or(size));
                            let font = if item.bold { bold(font) } else { font.clone() };
                            let comment = item
                                .comment
                                .as_ref()
                                .map_or(0., |comment| lcr_row::GAP + crate::text_metrics::java_text_width(comment, &font, size, window).ceil());
                            let text = crate::text_metrics::java_text_width(&item.text, &font, size, window).ceil();
                            text + comment + indent_width(item, window, cx)
                        }
                        // Each run's width is rounded, the first one with the blank between them.
                        _ => match &item.note {
                            Some(note) => width_of(&format!("{} ", item.text), &font) + width_of(note, &font),
                            None => match &item.font {
                                Some(own) => f32::from(java_string_width(&item.text, &own.font, own.size.unwrap_or(size), window)),
                                None => width_of(&item.text, &font),
                            },
                        },
                    };
                    if let Some(cells) = self.style.cells {
                        return Some(2. * (cells.border + cells.ipad) + self.icon_room(item, cx) + text + crate::colored_text::TEXT_BORDER);
                    }
                    Some(
                        SELECTION_INSET
                            + INNER_INSET
                            + self.icon_room(item, cx)
                            + self.mnemonic_room(window, cx)
                            + text
                            // `isReserveSpaceForExtraButtons`: the room of one button.
                            + if item.buttons.is_empty() { 0. } else { button_width(cx) }
                            + item.second_icon.as_ref().map_or(0., |icon| SECOND_ICON_LEFT + icon.size(window, cx).width + SECOND_ICON_RIGHT)
                            + item.secondary_width(&font, size, window)
                            // `customizeComponent`: the label's text is five spaces, then the shortcut.
                            + item.shortcut.as_ref().map_or(0., |shortcut| width_of(&format!("     {shortcut}"), &font))
                            + next_step_width(item)
                            + right_border
                            + SELECTION_INSET
                            + SELECTION_INSET,
                    )
                }
                ListEntry::Separator => None,
            })
            .fold(0., f32::max);
        let title = self.title.as_ref().map_or(0., |title| {
            let button = if self.style.could_pin { TitlePanel::button_width(window, cx) } else { 0. };
            TitlePanel::new(title.clone(), self.style.chooser).html(self.style.html_title).preferred_width(window, cx) + button
        });
        let header = self.title_height(cx);
        let (filter, height) = if self.search.is_some() {
            {
                let (outer, input, height) = search_geometry(cx);
                (
                    crate::search_field::field_preferred_width(window, cx) + f32::from(outer.left + outer.right + input.left + input.right),
                    height,
                )
            }
        } else {
            (0., 0.)
        };
        // `JBList.getPreferredSize`: at least as wide as its empty text.
        let empty_text =
            crate::status_text::preferred_width(self.empty_text(), window, cx) + 2. * self.style.cells.map_or(0., |c| c.border);
        let width = rows.max(title).max(filter).max(empty_text);
        let width = match self.style.width {
            // `JBViewport.getPreferredScrollableViewportSize` without a row.
            _ if self.entries.is_empty() && self.style.empty_height.is_none() => NO_ROWS_WIDTH.max(title).max(filter),
            // `JBList.getPreferredSize`: at least as wide as its empty text even so.
            Some(width) if self.scrolls() => width.max(empty_text) + f32::from(crate::scrollbar::THICKNESS),
            Some(width) => width.max(empty_text),
            None if (self.style.cells.is_some() || self.style.chooser) && self.scrolls() => width + f32::from(crate::scrollbar::THICKNESS),
            None => width,
        };
        // `setAdText`: the label added (its plain text in its border), then its text wrapped in
        // a div as wide as the content within the label's border, at least
        // `Popup.minimumHintWidth` (`wrapToSize`).
        let width = match &self.ad_text {
            Some(text) => ad_width(text, width, window, cx),
            None => width,
        };
        let width = if self.style.fixed_width { self.style.min_width } else { width.max(self.style.min_width) };
        let ad = self.labels_height(width.ceil(), window, cx);
        let (width, height) = (width.ceil(), (header + self.list_height(cx) + height + ad).max(self.style.min_height));
        // A chooser isn't a `WizardPopup`.
        let most = if self.style.chooser || self.style.cells.is_some() { height } else { max_height(height, window, cx) };
        let bar = if height > most { f32::from(crate::scrollbar::THICKNESS) } else { 0. };
        gpui::size(width + bar, height.min(most))
    }
}

/// `WizardPopup.MyContainer.computeNotBiggerDimension`: the content of a popup is at most as high as three quarters of the
/// screen, its border included.
fn max_height(height: f32, window: &Window, cx: &App) -> f32 {
    const MAX_HEIGHT: f32 = 600.;
    let border = 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
    match crate::popup_window::allowed_bounds(window, cx) {
        Some(screen) => {
            let screen = f32::from(screen.size.height);
            screen - (screen / 4.).floor() - border
        }
        None if height + border > MAX_HEIGHT + 50. => MAX_HEIGHT - border,
        None => height,
    }
}

/// `JBViewport.getPreferredScrollableViewportSize`: a list without a row is as large as this many
/// rows (`ide.preferred.scrollable.viewport.visible.rows`) this wide
/// (`ide.preferred.scrollable.viewport.fixed.width`), and half a row.
const NO_ROWS_COUNT: f32 = 10.;
const NO_ROWS_WIDTH: f32 = 256.;

/// A popup's speed search (`WizardPopup.mySpeedSearch`).
struct SpeedSearch {
    pattern: String,
    /// Every entry, which the pattern filters.
    all: Vec<ListEntry>,
    /// The popup's size when typing began.
    size: Option<gpui::Size<f32>>,
    /// The items that show, as their places in `all`.
    shown: Vec<usize>,
    /// The closest of them in a `chooser` (`NameFilteringListModel`).
    closest: crate::closest_match::ClosestMatch,
}

/// `ListWithFilter.mySearchField`: the field, and its border below.
fn chooser_field_height(cx: &App) -> f32 {
    crate::search_field::field_height(cx) + 1.
}

/// The speed search's pattern field (`ListPopupImpl.mySpeedSearchPatternField`, a
/// `SearchTextField` as `AbstractPopup.customizeSearchFieldLook` shows it): the search icon, the
/// pattern and the clear icon, a line below, at the popup's top. A `chooser`'s is
/// `ListWithFilter.mySearchField`: a usual one without a border, as wide as the popup; or, `bordered`, just a usual one.
fn render_pattern_field(
    pattern: String,
    nothing_found: bool,
    chooser: bool,
    bordered: bool,
    width: f32,
    popup: gpui::WeakEntity<ListPopup>,
    cx: &App,
) -> gpui::AnyElement {
    // A pasted line's end shows as a space (a text field's `filterNewlines`).
    let pattern = pattern.replace(['\n', '\r'], " ");
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let none = gpui::Edges::<Pixels>::default();
    let (outer, input, height) = match (bordered, chooser) {
        (true, _) => (gpui::Edges::all(px(crate::form::FIELD_INSETS)), none, crate::form::field_height(cx)),
        (false, true) => (none, none, chooser_field_height(cx)),
        (false, false) => search_geometry(cx),
    };
    let margins = match (bordered, chooser) {
        (true, _) => crate::form::field_margins(),
        (false, true) => crate::search_field::margins(),
        (false, false) => none,
    };
    let field_height = if chooser { crate::search_field::field_height(cx) } else { metrics.height as f32 };
    // `SideBorder`'s `JBColor.border()`.
    let separator = if chooser { theme.color_or("Borders.color", 0x33353B) } else { theme.color_or("Popup.separatorColor", 0x33353B) };
    // `ListWithFilter.noHits`: `LightColors.RED`.
    let background = (chooser && nothing_found).then(|| theme.color_or("SearchField.errorBackground", 0x743A3A));
    let background = background.or_else(|| theme.color_opt("TextField.background").filter(|_| bordered));
    // The text field inside the borders (an empty border and no margins, `TextFieldWithoutMargins`),
    // its extensions laid out as `TextFieldWithPopupHandlerUI.updateIconsLayout` lays them.
    let left = outer.left + input.left;
    let top = outer.top + input.top;
    let field_width = width - f32::from(left + outer.right + input.right);
    let search = crate::field_extensions::Extension::search(false);
    let clear = crate::field_extensions::Extension::clear(true, move |window, cx| {
        popup.update(cx, |popup, cx| popup.set_pattern(String::new(), window, cx)).ok();
    });
    let layout = crate::field_extensions::layout(field_width, field_height, 0., margins, &[search.clone(), clear.clone()]);
    let holders: Vec<gpui::AnyElement> = [search, clear]
        .iter()
        .zip(layout.holders.iter().copied())
        .enumerate()
        .filter_map(|(index, (extension, holder))| crate::field_extensions::render_holder(("pattern-holder", index), extension, holder))
        .collect();
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .map(|field| match bordered {
            // The panel the field is in shows around it.
            true => field.bg(theme.color_or("Panel.background", 0x2B2D30)),
            // The line below the field (`customLine` at the bottom), inside the outer border.
            false => field.child(
                div().absolute().left(outer.left).right(outer.right).top(px(height) - outer.bottom - px(1.)).h(px(1.)).bg(separator),
            ),
        })
        .child(
            div()
                .absolute()
                .left(left)
                .top(top)
                .w(px(field_width))
                .h(px(field_height))
                .when_some(background, |field, color| field.bg(color))
                .when(bordered, |field| {
                    let radius = px(theme.int("Component.arc", 8) as f32 / 2.);
                    let line = div().absolute().top_0().left_0().size_full().rounded(radius).border_1();
                    field.rounded(radius).child(line.border_color(theme.color_or("Component.borderColor", 0x40434A)))
                })
                .children(holders)
                .child(
                    div()
                        .absolute()
                        .left(px(layout.text_left))
                        .right(px(layout.text_right))
                        .top(metrics.top_for_baseline((field_height as i32 - metrics.height) / 2 + metrics.ascent))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        // `AbstractPopup.updateSpeedSearchColors`.
                        .text_color(if nothing_found && !chooser {
                            theme.color_or("Label.errorForeground", 0xF0717A)
                        } else {
                            theme.color_or("TextField.foreground", 0xD1D3D9)
                        })
                        .child(pattern),
                ),
        )
        .into_any_element()
}

/// `JBUI.CurrentTheme.Popup.minimumHintWidth`.
const MINIMUM_HINT_WIDTH: f32 = 170.;

/// A popup's width with an ad (`AbstractPopup.setAdText`): the label added to content `width`
/// wide (its plain text in its border), then its text wrapped in a div as wide as the content
/// within the label's border, at least `Popup.minimumHintWidth` (`wrapToSize`). A text of several lines, HTML in IntelliJ, keeps
/// them and gets no other width.
pub fn ad_width(text: &str, width: f32, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let insets = ad_insets(cx);
    let border = f32::from(insets.left + insets.right);
    if text.contains('\n') {
        let runs = [Run::new(text.to_owned(), font, ad_colors(cx).1)];
        return width.max(wrapped_text::natural_width(&runs, ad_font_size(cx).round(), window, cx).ceil() + border);
    }
    let plain = f32::from(java_string_width(text, &font, ad_font_size(cx), window)) + border;
    let content = width.max(plain);
    content.max((content - border).max(MINIMUM_HINT_WIDTH) + border)
}

/// The ad's font (`HintUtil.createAdComponent`): the label font changed by
/// `Popup.Advertiser.fontSizeOffset`, at least 11.
fn ad_font_size(cx: &App) -> Pixels {
    let theme = cx.theme();
    crate::fonts::relative_size(theme.ui_font_size, theme.int("Popup.Advertiser.fontSizeOffset", -2) as i32).max(px(11.))
}

/// `JBUI.CurrentTheme.Advertiser.border`'s insets (`Popup.Advertiser.borderInsets`).
fn ad_insets(cx: &App) -> gpui::Edges<Pixels> {
    cx.theme().insets("Popup.Advertiser.borderInsets", jolt_theme::Insets::new(6, 20, 6, 20))
}

/// The ad's text in a popup `width` wide: a div in HTML (`wrapToSize`), whose font has a whole size (`BasicHTML` takes the
/// style from `Font.getSize`). So it can be a little wider than [`ad_width`] measured, and go on in a second line.
fn ad_lines(text: &SharedString, width: f32, window: &Window, cx: &App) -> (WrappedText, f32) {
    let theme = cx.theme();
    let insets = ad_insets(cx);
    let least = if text.contains('\n') { 0. } else { MINIMUM_HINT_WIDTH };
    let room = (width - f32::from(insets.left + insets.right)).max(least);
    let runs = vec![Run::new(text.clone(), crate::fonts::ui_font(&theme.ui_font_family), ad_colors(cx).1)];
    let size = ad_font_size(cx).round();
    let lines = wrapped_text::layout(&runs, room, size, false, window, cx);
    let height = wrapped_text::height(&lines);
    (WrappedText::new(runs, room, size).laid_out(lines), height)
}

/// The height of the ad `text` in a popup `width` wide, with its border.
pub fn ad_height(text: &SharedString, width: f32, window: &Window, cx: &App) -> f32 {
    let insets = ad_insets(cx);
    f32::from(insets.top + insets.bottom) + ad_lines(text, width, window, cx).1
}

/// The ad label (`HintUtil.createAdComponent`): its text in `Popup.Advertiser.foreground` over
/// `Popup.Advertiser.background`, in its border. The lines are those of a popup `width` wide.
pub fn render_ad(text: SharedString, width: f32, window: &Window, cx: &App) -> gpui::AnyElement {
    let insets = ad_insets(cx);
    let (lines, height) = ad_lines(&text, width, window, cx);
    div()
        .relative()
        .flex_none()
        .w_full()
        .min_w(px(width))
        .h(insets.top + insets.bottom + px(height))
        .bg(ad_colors(cx).0)
        .child(div().absolute().left(insets.left).top(insets.top).child(lines))
        .into_any_element()
}

/// The ad's background and foreground.
fn ad_colors(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    let background = theme.color_chain(&["Popup.Advertiser.background", "Popup.background"], 0x26282C);
    (background, theme.color_chain(&["Popup.Advertiser.foreground", "Label.infoForeground"], 0x868A91))
}

/// `JBUI.CurrentTheme.BigPopup.advertiserBorder`'s insets, which [`ListPopup::with_hint`]'s label has.
fn hint_insets(cx: &App) -> gpui::Edges<Pixels> {
    cx.theme().insets("SearchEverywhere.Advertiser.borderInsets", jolt_theme::Insets::new(6, 20, 6, 20))
}

/// The room of [`ListPopup::with_hint`]'s label under a list, its gap included.
fn hint_height(cx: &App) -> f32 {
    crate::form_layout::GRID_CELL_GAP + label_height(hint_insets(cx), cx)
}

fn label_height(insets: gpui::Edges<Pixels>, cx: &App) -> f32 {
    let metrics = FontMetrics::new(&cx.theme().ui_font_family, ad_font_size(cx), FontWeight::NORMAL, cx);
    f32::from(insets.top + insets.bottom) + metrics.height as f32
}

fn render_label(text: SharedString, width: f32, insets: gpui::Edges<Pixels>, cx: &App) -> gpui::AnyElement {
    let theme = cx.theme();
    let size = ad_font_size(cx);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let (background, foreground) = ad_colors(cx);
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(label_height(insets, cx)))
        .bg(background)
        .child(
            div()
                .absolute()
                .left(insets.left)
                .top(insets.top + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                .line_height(metrics.line_height())
                .font(crate::fonts::ui_font(&theme.ui_font_family))
                .text_size(size)
                .whitespace_nowrap()
                .text_color(foreground)
                .child(text),
        )
        .into_any_element()
}

// AbstractPopup.customizeSearchFieldLook: outside border, bottom rule and input insets.
fn search_geometry(cx: &App) -> (gpui::Edges<Pixels>, gpui::Edges<Pixels>, f32) {
    let t = cx.theme();
    let outside = t.insets("Popup.SearchField.borderInsets", jolt_theme::Insets::new(4, 12, 4, 12));
    let input = t.insets("Popup.SearchField.inputInsets", jolt_theme::Insets::new(4, 8, 8, 2));
    // The text field's height: the font's (`FontMetrics.getHeight`), or the icon's.
    let line = px(FontMetrics::new(&t.ui_font_family, t.ui_font_size, FontWeight::NORMAL, cx).height as f32);
    let height = outside.top + outside.bottom + input.top + input.bottom + line.max(px(ICON_SIZE)) + px(1.);
    (outside, input, f32::from(height))
}

impl ListPopup {
    /// The height of the labels under the list in a popup `width` wide.
    fn labels_height(&self, width: f32, window: &Window, cx: &App) -> f32 {
        let ad = self.ad_text.as_ref().map_or(0., |ad| ad_height(ad, width, window, cx));
        ad + if self.hint.is_some() { hint_height(cx) } else { 0. }
    }
}

impl Render for ListPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.expandable_track(window, cx);
        self.fit_to_scale(window, cx);
        let size = self.size(window, cx);
        self.drawn_width = size.width;
        self.unfiltered_size = Some(size);
        let theme = cx.theme();
        let background = self.background(cx);
        let foreground = theme.color_or("List.foreground", 0xD1D3D9);
        let disabled = theme.color_or("Label.disabledForeground", 0x4C4F56);
        let selection = crate::jb_list::selection_background(theme, !self.style.unfocused);
        let shortcut_color = theme.color_or("MenuItem.acceleratorForeground", 0x73767C);
        // `PopupListElementRenderer.customizeComponent`: a selected row's shortcut.
        let selected_shortcut_color = theme.color_or("MenuItem.acceleratorSelectionForeground", 0xBBBBBB);
        let separator = theme.color_or("Popup.separatorColor", 0x33353B);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
        let row_height = row_height(cx);
        let baseline = metrics.label_baseline(0, row_height as i32);
        let text = |text: SharedString, x: f32, color| {
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(color)
                .child(text)
        };
        let width = size.width;
        let mnemonic_room = self.mnemonic_room(window, cx);
        // `JBUI.CurrentTheme.Popup.mnemonicForeground`.
        let mnemonic_color = theme.color_chain(&["Popup.mnemonicForeground", "Component.infoForeground"], 0x868A91);
        let column_x = self.column_x(window, cx);
        let selected_foreground = crate::jb_list::selection_foreground(theme, !self.style.unfocused);
        let column_color = theme.color_or("Label.infoForeground", 0x73767C);
        // `RenderingUtil.isFocused` and `forceFocusedSelectionForeground`.
        let forced_foreground = !self.style.unfocused && crate::current_theme::tree::forced_selection_foreground(theme).is_some();
        let colored = self.style.colored_renderer.is_some();
        let cells = self.style.cells;
        let selected_foreground = cells.map_or(selected_foreground, |cells| cells.selection_foreground);
        let (selection_inset, selection_radius) = (self.selection_inset(), self.selection_radius());
        let sized_icons = self.style.sized_icons;
        let icon_size = self.icon_size(cx);
        let button_width = button_width(cx);
        let separator_height = self.separator_height();
        let (separator_y, separator_x) = match self.style.plain_separators {
            true => (0., 0.),
            false => (self.style.separator_border.0 + SEPARATOR_INSET_Y, self.style.separator_border.1 + SEPARATOR_INSET_X),
        };
        let rows: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                ListEntry::Separator => div()
                    .relative()
                    .h(px(separator_height))
                    .w(px(width))
                    .child(
                        div().absolute().left(px(separator_x)).top(px(separator_y)).w(px(width - 2. * separator_x)).h(px(1.)).bg(separator),
                    )
                    .into_any_element(),
                ListEntry::Header(text) => render_header(text.clone(), index == 0, width, cx),
                // `SelectablePanel` with `configListRendererFlexibleHeight`: the row's own content
                // over the selection, inset and rounded as the list's rows are.
                ListEntry::Item(item) if item.custom.is_some() => {
                    let custom = item.custom.clone().expect("a custom row");
                    let selected = self.selected == Some(index) && item.enabled;
                    let content = (custom.render)(selected, window, cx);
                    let selection_inset = custom.inset.unwrap_or(selection_inset);
                    div()
                        .id(("list-popup-item", index))
                        .relative()
                        .when(item.unported && crate::unported::enabled(), |row| row.child(crate::unported::overlay()))
                        .h(px(custom.height))
                        .w(px(width))
                        .when_some(custom.background, |row, color| row.bg(color))
                        .when(selected, |row| {
                            row.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(selection_inset))
                                    .right(px(selection_inset))
                                    .rounded(px(selection_radius))
                                    .bg(custom.selection.unwrap_or(selection)),
                            )
                        })
                        .child(div().absolute().top_0().left_0().size_full().child(content))
                        .into_any_element()
                }
                ListEntry::Item(item) => {
                    let selected = self.selected == Some(index) && item.enabled;
                    let expanded = self.expandable.expanded() == Some(&index);
                    let color = if !item.enabled {
                        // A renderer's own color for it, as a row that can't be selected keeps it.
                        item.color.unwrap_or(disabled)
                    } else if selected && (colored || cells.is_some() || self.style.flat) {
                        selected_foreground
                    } else if selected {
                        foreground
                    } else {
                        item.color.unwrap_or(foreground)
                    };
                    let content_x = self.content_x();
                    let text_x = content_x + self.icon_room(item, cx) + mnemonic_room + indent_width(item, window, cx);
                    // The number, right-aligned in its column, in the selection's color while selected.
                    let mnemonic = self.mnemonic(index).map(|digit| {
                        let digit = digit.to_string();
                        let digit_width = f32::from(java_string_width(&digit, &font, font_size, window));
                        let color = if selected { selected_foreground } else { mnemonic_color };
                        text(digit.into(), text_x - MNEMONIC_RIGHT - digit_width, color)
                    });
                    let row = div()
                        .id(("list-popup-item", index))
                        .relative()
                        .when(item.unported && crate::unported::enabled(), |row| row.child(crate::unported::overlay()))
                        .h(px(row_height))
                        .w(px(width))
                        .when(selected, |row| {
                            let selection = div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(selection_inset))
                                .right(px(selection_inset))
                                .rounded(px(selection_radius))
                                .bg(selection);
                            // A row the hint continues draws as its start, past the list's edge.
                            row.child(if expanded { selection.right_0().rounded_r_none() } else { selection })
                        })
                        .children(
                            if selected { item.selected_icon.clone().or_else(|| item.icon.clone()) } else { item.icon.clone() }
                                .filter(|path| path != EMPTY_ICON)
                                .map(|path| {
                                    let is_checkmark = path.as_ref() == CHECKMARK;
                                    let path = match path.as_ref() {
                                        CHECKMARK => crate::popup_menu::checkmark(cx.theme(), item.enabled, selected).into(),
                                        _ => path,
                                    };
                                    let id = item.id.clone();
                                    div()
                                        .id("list-popup-icon")
                                        .absolute()
                                        // A sized icon centers its icon in its slot, the slot
                                        // centered in the row.
                                        // (`SizedIcon.paintIcon`'s integer halves, toward zero.)
                                        .left(px(content_x + sized_icons.map_or(0., |(slot, size)| ((slot - size) / 2.).trunc())))
                                        .top(px(match sized_icons {
                                            Some((slot, size)) => ((row_height - slot) / 2.).floor() + ((slot - size) / 2.).trunc(),
                                            None => ((row_height - icon_size) / 2.).floor(),
                                        }))
                                        .child({
                                            // An icon with a badge is as large as the others with it.
                                            let own = if item.badge.is_some() { ICON_SIZE } else { icon_size };
                                            let shown = icon(path).size(px(sized_icons.map_or(own, |(_, size)| size)));
                                            // `ActionStepBuilder.calcRawIcons`: the check mark has an icon of its own for that.
                                            let shown = shown.disabled(!item.enabled && !is_checkmark).marked(item.mark);
                                            let shown = match item.icon_color {
                                                Some(color) => shown.stroke(color),
                                                None => shown,
                                            };
                                            if let Some(color) = item.badge { shown.badge(color) } else { shown }
                                        })
                                        .when_some(self.on_icon_click.clone(), |icon, on_icon_click| {
                                            icon.on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if let Some((icon, selected)) = on_icon_click(&id, cx)
                                                    && let Some(ListEntry::Item(item)) = this.entries.get_mut(index)
                                                {
                                                    item.icon = icon;
                                                    item.selected_icon = selected;
                                                    cx.notify();
                                                }
                                            }))
                                        })
                                }),
                        )
                        .children(mnemonic)
                        .child(match self.style.width {
                            // The renderer's component is as wide as the list: the text is cut off.
                            Some(_) => div().absolute().top_0().left(px(text_x)).right_0().h_full().overflow_hidden().child(text(
                                item.text.clone(),
                                0.,
                                color,
                            )),
                            // Cut off at the buttons.
                            None if selected && !item.buttons.is_empty() => {
                                let taken = SELECTION_INSET + item.buttons.len() as f32 * button_width + BUTTON_SEPARATOR_WIDTH;
                                div().absolute().top_0().left(px(text_x)).right(px(taken)).h_full().overflow_hidden().child(text(
                                    item.text.clone(),
                                    0.,
                                    color,
                                ))
                            }
                            // `SimpleColoredComponent.getTextBaseLine` with the row's font, cut off at the list's edge.
                            None if let Some(own) = &item.font => {
                                let metrics = own.metrics(font_size, cx);
                                let (top, line) = metrics.whole_line(metrics.colored_component_baseline(row_height as i32));
                                div().absolute().top_0().left(px(text_x)).right_0().h_full().overflow_hidden().child(
                                    text(item.text.clone(), 0., color)
                                        .font(own.font.clone())
                                        .text_size(own.size.unwrap_or(font_size))
                                        .top(top)
                                        .line_height(line),
                                )
                            }
                            // `SwingUtilities.layoutCompoundLabel`, inside the same border at both sides.
                            None if self.style.fixed_width && !self.style.colored_rows && !item.bold => {
                                let available = width - text_x - content_x;
                                text(clip_string(&item.text, available, &font, font_size, window).into(), text_x, color)
                            }
                            None => text(item.text.clone(), text_x, color).when(item.bold, |text| text.font_weight(FontWeight::SEMIBOLD)),
                        })
                        .children(item.note.clone().map(|note| {
                            let before = java_string_width(&format!("{} ", item.text), &font, font_size, window);
                            text(note, text_x + f32::from(before), crate::color_util::gray())
                        }))
                        .children(item.comment.clone().map(|comment| {
                            if self.style.colored_cells {
                                let before = colored_comment_x(&item.text, &font, font_size, window);
                                // `ColoredListCellRenderer.append`: all of a selected row has the selection's color.
                                return text(comment, text_x + before, if selected { selected_foreground } else { column_color });
                            }
                            let before = crate::text_metrics::java_text_width(&item.text, &font, font_size, window).ceil();
                            // `LcrSimpleColoredTextImpl.calculateAttributes`: gray in a selected row too.
                            text(comment, text_x + before + lcr_row::GAP, if item.enabled { column_color } else { disabled })
                        }))
                        // `OptionListCellRenderer`: the option in grey, or the selection's color,
                        // where the description's padding ends: an offset from the renderer's own
                        // left (`SimpleColoredComponent.doPaintText`), though its preferred width
                        // counts the padding as the description's width.
                        .children(item.column.clone().zip(column_x).map(|(column, column_x)| {
                            text(column, content_x + column_x, if selected { selected_foreground } else { column_color })
                        }))
                        // `mySecondaryIconLabel`, which looks the same in a disabled row.
                        .children(item.second_icon.clone().map(|second| {
                            let size = second.size(window, cx);
                            let string_width = |text: &str| f32::from(java_string_width(text, &font, font_size, window));
                            let left = if item.second_icon_at_end {
                                let shortcut = item.shortcut.as_ref().map_or(0., |shortcut| string_width(&format!("     {shortcut}")));
                                let secondary = item.secondary_width(&font, font_size, window);
                                let end = width - 2. * SELECTION_INSET - next_step_width(&item) - shortcut - secondary;
                                end - SECOND_ICON_RIGHT - size.width
                            } else {
                                text_x + string_width(&item.text) + SECOND_ICON_LEFT
                            };
                            let top = ((row_height - size.height) / 2.).floor();
                            div().absolute().left(px(left)).top(px(top)).child(second.draw(false))
                        }))
                        // `mySecondaryTextLabel`.
                        .children(item.secondary.clone().map(|secondary| {
                            let own = item.secondary_text_width(&secondary, &font, font_size, window);
                            let shortcut = item.shortcut.as_ref().map(|shortcut| format!("     {shortcut}"));
                            let shortcut = shortcut.map_or(0., |text| f32::from(java_string_width(&text, &font, font_size, window)));
                            let color = match (item.enabled, selected) {
                                (false, _) => disabled,
                                (true, true) if forced_foreground => selected_foreground,
                                _ => column_color,
                            };
                            let shown = text(secondary, width - 2. * SELECTION_INSET - next_step_width(&item) - shortcut - own, color);
                            match &item.secondary_font {
                                Some(own) => {
                                    let metrics = own.metrics(font_size, cx);
                                    let (top, line) = metrics.whole_line(metrics.colored_component_baseline(row_height as i32));
                                    shown.font(own.font.clone()).text_size(own.size.unwrap_or(font_size)).top(top).line_height(line)
                                }
                                None => shown,
                            }
                        }))
                        // The label's text begins with five spaces.
                        .children(item.shortcut.clone().map(|shortcut| {
                            let shortcut: SharedString = format!("     {shortcut}").into();
                            let shortcut_width = f32::from(java_string_width(&shortcut, &font, font_size, window));
                            // A disabled label's color (`myShortcutLabel.setEnabled`).
                            let color = match (item.enabled, selected) {
                                (false, _) => disabled,
                                (true, true) => selected_shortcut_color,
                                (true, false) => shortcut_color,
                            };
                            text(shortcut, width - 2. * SELECTION_INSET - next_step_width(&item) - shortcut_width, color)
                        }))
                        // `myNextStepLabel`: the arrow at the content's end. The row's right border is
                        // the selection inset where the renderer has a shortcut label, whose own
                        // border takes the rest, and else twice that less the buttons separator's
                        // width (`customizeComponent`'s `expectedRightInset`).
                        .when(item.submenu && item.enabled, |row| {
                            let border = match self.style.colored_renderer {
                                Some(_) => 2. * SELECTION_INSET - BUTTON_SEPARATOR_WIDTH,
                                None => SELECTION_INSET,
                            };
                            row.child(
                                div()
                                    .absolute()
                                    .left(px(width - border - ICON_SIZE))
                                    .top(px(((row_height - ICON_SIZE) / 2.).floor()))
                                    .child(icon("expui/general/chevronRight.svg")),
                            )
                        })
                        .when(selected && !item.buttons.is_empty(), |row| {
                            row.child(self.render_buttons(&item.buttons, icon_size, window, cx))
                        })
                        .children(self.expandable.bounds_recorder(&index));
                    match &item.tooltip {
                        Some(text) => crate::help_tooltip::HelpTooltip::new(text.clone())
                            .install_on(row, ("list-popup-tooltip", index), window, cx)
                            .into_any_element(),
                        None => row.into_any_element(),
                    }
                }
            })
            .collect();
        let header = self.title.clone().map(|title| {
            let mut panel = TitlePanel::new(title, self.style.chooser).html(self.style.html_title);
            if self.style.could_pin {
                panel = panel.button(self.render_pin(cx));
            }
            let panel = panel.render(width, window, cx);
            // A `WizardPopup` always moves (`init`'s `forceMovable`), another one when it is told to.
            if self.style.chooser && !self.style.movable {
                return panel;
            }
            let this = cx.weak_entity();
            crate::popup_window::moved_by_title(panel, move |_, cx| _ = this.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed)))
        });
        let filter = self.search.clone().map(|field| {
            let (outer, input, height) = search_geometry(cx);
            let search = crate::field_extensions::Extension::search(false);
            div().w_full().flex_none().h(px(height)).pt(outer.top).pb(outer.bottom).pl(outer.left).pr(outer.right).child(
                div()
                    .size_full()
                    .border_b_1()
                    .border_color(separator)
                    .flex()
                    .items_center()
                    .pt(input.top)
                    .pb(input.bottom)
                    .pl(input.left)
                    .pr(input.right)
                    .child(icon(search.icon.unwrap()))
                    .gap(px(search.gap + search.after_icon_offset))
                    .child(div().flex_1().min_w_0().h_full().child(field)),
            )
        });
        // The list's empty text (`JBList`'s `StatusText`), when nothing matches the pattern.
        let nothing = self.entries.is_empty().then(|| {
            let header = self.title_height(cx);
            let ad = self.labels_height(width, window, cx);
            let field = if self.search.is_some() { search_geometry(cx).2 } else { 0. };
            let taken = self.pattern_height(cx) + header + ad + field;
            let owner = gpui::size(width, size.height - taken);
            crate::status_text::status_text(self.empty_text().into(), owner, true, window, cx)
        });
        // A window of its own (`HeavyWeightWindow`), rounded by the runtime; its border on the
        // window in a dark theme, else the content's (`popup_window`).
        let border = crate::popup_window::default_content_border(cx);
        div()
            .when(self.search.is_some(), |d| d.on_action(cx.listener(Self::search_action)))
            .track_focus(&self.focus_handle)
            .key_context(self.key_contexts().as_str())
            .when(self.on_action.is_some(), |d| d.on_action(cx.listener(Self::perform)))
            .on_key_down(cx.listener(Self::on_key_down))
            .when(self.row_menu.is_some(), |popup| {
                popup.on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| this.show_row_menu(event.position, window, cx)),
                )
            })
            .size_full()
            .relative()
            .bg(background)
            .font(font)
            .text_size(font_size)
            // The content's center (the list, which the popup's size can leave room below) and
            // its south (the ad, `setFooterComponent`).
            .children(self.render_scale_fit(cx))
            .children(self.render_mouse_listener())
            .child(crate::popup_window::bordered(
                border,
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .when_some(header, |list, header| list.child(header))
                    .children(filter)
                    .children(self.pattern().map(|pattern| {
                        render_pattern_field(
                            pattern.to_owned(),
                            self.entries.is_empty(),
                            self.style.chooser,
                            self.style.cells.is_some(),
                            width,
                            cx.entity().downgrade(),
                            cx,
                        )
                    }))
                    .child(self.list_pane(rows, cx).children(nothing))
                    .when_some(self.hint.clone(), |list, hint| {
                        let gap = div()
                            .flex_none()
                            .h(px(crate::form_layout::GRID_CELL_GAP))
                            .bg(cx.theme().color_or("Panel.background", 0x191A1C));
                        list.child(gap).child(render_label(hint, width, hint_insets(cx), cx))
                    })
                    .when_some(self.ad_text.clone(), |list, ad| list.child(render_ad(ad, width, window, cx))),
            ))
            .children(self.context_menu.render(window))
    }
}

/// A list's `paste` (`BasicListUI`'s input map).
pub(crate) fn is_paste(keystroke: &gpui::Keystroke, cx: &App) -> bool {
    keystroke.key == "v" && keystroke.modifiers == gpui::Modifiers::secondary_key(cx)
        || cfg!(not(target_os = "macos")) && keystroke.key == "insert" && keystroke.modifiers == gpui::Modifiers::shift()
}

/// `createButtonsSeparator`'s preferred width: a line with a gap of 1 at each side.
const BUTTON_SEPARATOR_WIDTH: f32 = 1. + 2. * 1.;

/// `InlineActionsUtil.buttonWidth`.
fn button_width(cx: &App) -> f32 {
    ICON_SIZE + 2. * cx.theme().int("List.Button.leftRightInset", 8) as f32
}

fn bold(font: &gpui::Font) -> gpui::Font {
    gpui::Font { weight: FontWeight::SEMIBOLD, ..font.clone() }
}

/// The room of an item's level: its spaces, each a text of the row with the gap after it.
fn indent_width(item: &ListItem, window: &Window, cx: &App) -> f32 {
    if item.indent == 0 {
        return 0.;
    }
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    item.indent as f32 * (crate::text_metrics::java_text_width(" ", &font, theme.ui_font_size, window).ceil() + lcr_row::GAP)
}

/// How much wider a row with a next step is (`PopupListElementRenderer.customizeComponent` in the
/// New UI). Without one, the shortcut label's right border and the row's take the selection inset
/// each. With one that can be selected, the row keeps only its own (the arrow ends there); the shortcut label's border
/// gives up the buttons separator's width; and the arrow comes after a gap of 20, or 6 after a
/// shortcut.
fn next_step_width(item: &ListItem) -> f32 {
    let gap = match (item.submenu && item.enabled, item.shortcut.is_some()) {
        (false, _) => return 0.,
        (true, false) => 20.,
        (true, true) => 6.,
    };
    gap + ICON_SIZE - BUTTON_SEPARATOR_WIDTH
}

/// `GroupHeaderSeparator`'s caption font: the medium font in bold (`JBFont.smallOrNewUiMedium`).
fn header_metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, header_font_size(cx), FontWeight::BOLD, cx)
}

/// `JBFont.medium`: the label font a point smaller.
fn header_font_size(cx: &App) -> gpui::Pixels {
    cx.theme().ui_font_size - px(1.)
}

/// `SeparatorWithText.getVgap`: `isUnderNativeMacLookAndFeel` is whether the theme is dark.
fn separator_with_text_vgap(cx: &App) -> f32 {
    if cx.theme().is_dark() { 1. } else { 3. }
}

/// `SeparatorWithText.getPreferredElementSize`'s height: a line, or the bold caption's height,
/// and the gap above and below.
fn separator_with_text_height(caption: Option<&str>, cx: &App) -> f32 {
    let label = match caption {
        Some(_) => {
            let theme = cx.theme();
            FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx).height as f32
        }
        None => 1.,
    };
    label + 2. * separator_with_text_vgap(cx)
}

/// `JBUI.CurrentTheme.Popup.separatorInsets` (4 above and below the line, 8 at its ends) and
/// `separatorLabelInsets` (3 above and below the caption, 16 at its sides).
const HEADER_LINE_INSET_Y: f32 = 4.;
const HEADER_LINE_INSET_X: f32 = 8.;
const HEADER_LABEL_INSET_Y: f32 = 3.;
const HEADER_LABEL_INSET_X: f32 = 16.;

/// `GroupHeaderSeparator.getPreferredElementSize`: the caption with its insets, and the line with
/// its insets unless hidden.
pub(crate) fn header_height(hide_line: bool, cx: &App) -> f32 {
    let line = if hide_line { 0. } else { 2. * HEADER_LINE_INSET_Y + 1. };
    line + header_metrics(cx).height as f32 + 2. * HEADER_LABEL_INSET_Y
}

pub(crate) fn header_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
    f32::from(java_string_width(text, &font, header_font_size(cx), window)) + 2. * HEADER_LABEL_INSET_X
}

/// `GroupHeaderSeparator.paintComponent`: the line (`Popup.separatorColor`), then the caption in
/// `Popup.separatorForeground` below it, centered in its insets.
pub(crate) fn render_header(text: SharedString, hide_line: bool, width: f32, cx: &App) -> gpui::AnyElement {
    let size = gpui::size(width, header_height(hide_line, cx));
    header_in(text, hide_line, size, HEADER_LABEL_INSET_X, cx).into_any_element()
}

/// The same for a size that isn't its own; the caption is `left` from the left.
pub(crate) fn header_in(text: SharedString, hide_line: bool, size: gpui::Size<f32>, left: f32, cx: &App) -> gpui::Div {
    let metrics = header_metrics(cx);
    let line = if hide_line { 0. } else { 2. * HEADER_LINE_INSET_Y + 1. };
    // `SwingUtilities.layoutCompoundLabel`, which halves in whole pixels.
    let room = (size.height - line - 2. * HEADER_LABEL_INSET_Y) as i32;
    let top = line + HEADER_LABEL_INSET_Y + (room / 2 - metrics.height / 2) as f32;
    let width = size.width;
    div()
        .relative()
        .h(px(size.height))
        .w(px(width))
        .when(!hide_line, |header| {
            header.child(
                div()
                    .absolute()
                    .left(px(HEADER_LINE_INSET_X))
                    .top(px(HEADER_LINE_INSET_Y))
                    .w(px(width - 2. * HEADER_LINE_INSET_X))
                    .h(px(1.))
                    .bg(cx.theme().color_or("Popup.separatorColor", 0x33353B)),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top) + metrics.top_for_baseline(metrics.ascent))
                .line_height(metrics.line_height())
                .font(crate::fonts::ui_font(&cx.theme().ui_font_family))
                .text_size(header_font_size(cx))
                .font_weight(FontWeight::BOLD)
                .whitespace_nowrap()
                .text_color(cx.theme().color_or("Popup.separatorForeground", 0x868A91))
                .child(text),
        )
}

/// A list popup in a window of its own (`HeavyWeightWindow`), as IntelliJ shows popups that may
/// reach past the frame: opened at a screen point, closed when chosen from, dismissed or left.
pub struct PopupWindow {
    handle: std::rc::Rc<std::cell::Cell<Option<gpui::WindowHandle<ListPopup>>>>,
    /// Not closed yet, also while its window is still to come.
    open: std::rc::Rc<std::cell::Cell<bool>>,
    popup: gpui::Entity<ListPopup>,
    /// Closes it and its steps without telling whoever opened it.
    discard: std::rc::Rc<dyn Fn(&mut App)>,
}

impl PopupWindow {
    /// Opens `entries` in a popup whose top left is `origin` on the screen; `on_choose` gets the
    /// chosen item's id once the popup has closed.
    pub fn open(
        title: Option<SharedString>,
        entries: Vec<ListEntry>,
        style: ListStyle,
        origin: Point<Pixels>,
        parent: &Window,
        on_choose: impl FnOnce(SharedString, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        use gpui::AppContext as _;
        let popup = cx.new(|cx| ListPopup::new(title, entries, cx).with_style(style));
        Self::open_popup(
            popup,
            origin,
            parent,
            move |chosen, cx| {
                if let Some(id) = chosen {
                    on_choose(id, cx)
                }
            },
            cx,
        )
    }

    /// Opens the popup of a toolbar button's action group (`ActionButton.showActionGroupPopup`), which stays open for its
    /// toggles as the option says: `entries` are its items as they are, `perform` performs one.
    pub fn open_group(
        entries: impl Fn(&mut App) -> Option<Vec<ListEntry>> + 'static,
        origin: Point<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        cx: &mut App,
    ) -> Option<Self> {
        use gpui::AppContext as _;
        let (shown, perform) = (entries(cx)?, std::rc::Rc::new(perform));
        let choose = perform.clone();
        let popup = cx.new(|cx| {
            let mut popup = ListPopup::new(None, shown, cx).with_style(ListStyle::actions());
            popup.set_toggles(Toggles::new(move |id, cx| perform(id, cx), entries));
            popup
        });
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            if let Some(id) = chosen {
                choose(id, cx);
            }
        };
        Some(Self::open_popup(popup, origin, parent, on_close, cx))
    }

    /// Opens `popup` whose top left is `origin` on the screen; `on_close` gets the chosen item's
    /// id, or none when the popup was dismissed, once it has closed.
    pub fn open_popup(
        popup: gpui::Entity<ListPopup>,
        origin: Point<Pixels>,
        parent: &Window,
        on_close: impl FnOnce(Option<SharedString>, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        Self::open_window(popup, origin, parent, true, on_close, cx)
    }

    /// Opens `popup` without taking the focus (`setRequestFocus(false)`): its owner keeps it, hands
    /// the popup the keys (`ListPopup::key`) and closes it (`close`).
    pub fn open_unfocused(
        popup: gpui::Entity<ListPopup>,
        origin: Point<Pixels>,
        parent: &Window,
        on_close: impl FnOnce(Option<SharedString>, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        Self::open_window(popup, origin, parent, false, on_close, cx)
    }

    fn open_window(
        popup: gpui::Entity<ListPopup>,
        origin: Point<Pixels>,
        parent: &Window,
        focus: bool,
        on_close: impl FnOnce(Option<SharedString>, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        let shown = popup.clone();
        let size = popup.read(cx).size_for_window(parent, cx);
        let origin = crate::popup_window::fitted(origin, size, parent, cx);
        let origin = crate::popup_window::shown_at(origin, crate::popup_window::default_content_border(cx));
        let bounds = gpui::Bounds::new(origin, size.map(px));
        popup.update(cx, |popup, _| popup.screen_bounds = Some(bounds));
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus,
            kind: crate::popup_window::kind(parent),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let handle: std::rc::Rc<std::cell::Cell<Option<gpui::WindowHandle<ListPopup>>>> = std::rc::Rc::default();
        let is_step = popup.read(cx).style.nested;
        let owned = || if is_step { crate::popup_window::Owned::step_of(parent) } else { crate::popup_window::Owned::by(parent) };
        let owned = std::rc::Rc::new(std::cell::Cell::new(focus.then(owned)));
        let open = std::rc::Rc::new(std::cell::Cell::new(true));
        let close = {
            let (handle, open) = (handle.clone(), open.clone());
            move |cx: &mut App| {
                owned.take();
                open.set(false);
                if let Some(window) = handle.take() {
                    cx.defer(move |cx| {
                        window.update(cx, |_, window, _| window.remove_window()).ok();
                    });
                }
            }
        };
        // Its next step, while that shows.
        let next: std::rc::Rc<std::cell::RefCell<Option<Self>>> = std::rc::Rc::default();
        let steps = next.clone();
        // `WizardPopup.disposeChildren`: the steps after it close with it.
        let discard: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |cx| {
            let step = steps.take();
            step.iter().for_each(|step| (step.discard)(cx));
            close(cx);
        });
        let on_close = std::cell::RefCell::new(Some(on_close));
        let discarded = discard.clone();
        let finish: std::rc::Rc<dyn Fn(Option<SharedString>, &mut App)> = std::rc::Rc::new(move |chosen, cx| {
            discarded(cx);
            if let Some(on_close) = on_close.borrow_mut().take() {
                on_close(chosen, cx);
            }
        });
        let (chosen, opened, own) = (finish.clone(), next.clone(), handle.clone());
        cx.subscribe(&popup, move |popup, event: &ListPopupEvent, cx| match event {
            // Its owner listens for what is chosen.
            ListPopupEvent::Chosen(_) if popup.read(cx).style.keep_open => {}
            ListPopupEvent::Chosen(id) => chosen(Some(id.clone()), cx),
            ListPopupEvent::Dismissed => chosen(None, cx),
            ListPopupEvent::Step(_) | ListPopupEvent::Hovered => {}
            ListPopupEvent::More(entries) => {
                if let Some(handle) = own.get() {
                    Self::open_next(entries.clone(), &popup, handle, &opened, cx);
                }
            }
        })
        .detach();
        let root = popup.clone();
        let left_close = std::rc::Rc::new(move |cx: &mut App| {
            if next.borrow().is_none() {
                finish(None, cx);
            }
        });
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = crate::popup_window::default_border(cx);
            crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            root.update(cx, |_, cx| {
                // Clicking elsewhere closes it (`cancelOnClickOutside`).
                // The runtime tells a window its state as it opens, which for an unfocused one is
                // inactive: only one that was active has been left.
                let mut was_active = focus;
                cx.observe_window_activation(window, move |_, window, cx| {
                    if window.is_window_active() {
                        was_active = true;
                    } else if was_active {
                        // Not from within the popup's update: closing may tell the popup.
                        let left_close = left_close.clone();
                        let popup = cx.weak_entity();
                        cx.defer(move |cx| {
                            popup.update(cx, |popup, _| popup.left = true).ok();
                            left_close(cx);
                            // The owner may have stopped being active with it (`is_active`).
                            cx.refresh_windows();
                        });
                    }
                })
                .detach();
            });
            let focus = root.focus_handle(cx);
            window.focus(&focus, cx);
            root
        });
        let (opened, still_open) = (handle.clone(), open.clone());
        cx.spawn(async move |cx| {
            if let Ok(window) = task.await {
                if still_open.get() {
                    opened.set(Some(window));
                } else {
                    window.update(cx, |_, window, _| window.remove_window()).ok();
                }
            }
        })
        .detach();
        Self { handle, open, popup: shown, discard }
    }

    /// Opens a row's other actions beside it. What is chosen there is chosen from the popup too.
    fn open_next(
        entries: Vec<ListEntry>,
        parent: &gpui::Entity<ListPopup>,
        handle: gpui::WindowHandle<ListPopup>,
        next: &std::rc::Rc<std::cell::RefCell<Option<Self>>>,
        cx: &mut App,
    ) {
        use gpui::AppContext as _;
        // `ActionPopupOptions.convertForSubStep`.
        let (numbering, empty_icon) = (parent.read(cx).style.numbering, parent.read(cx).style.empty_icon);
        let style = ListStyle { nested: true, numbering, empty_icon, ..Default::default() };
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style));
        let Some((origin, _)) = step_place(parent, handle, &popup, cx) else { return };
        let (own, focus, parent) = (next.clone(), parent.focus_handle(cx), parent.clone());
        // `WizardPopup.goBack` leaves it for its parent; else both are left.
        let goes_back = std::rc::Rc::new(std::cell::Cell::new(false));
        let went_back = goes_back.clone();
        let closes_all = std::rc::Rc::new(std::cell::Cell::new(false));
        let closed_all = closes_all.clone();
        cx.subscribe(&popup, move |popup, event: &ListPopupEvent, cx| {
            went_back.set(matches!(event, ListPopupEvent::Dismissed) && !popup.read(cx).closes_all);
            closes_all.set(popup.read(cx).closes_all);
        })
        .detach();
        let on_close = move |id: Option<SharedString>, cx: &mut App| {
            own.take();
            parent.update(cx, |parent, _| parent.set_child(None));
            if let Some(id) = id {
                return parent.update(cx, |_, cx| cx.emit(ListPopupEvent::Chosen(id)));
            }
            if closed_all.get() {
                return parent.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
            }
            if !goes_back.get() {
                // Left for its parent, it closes alone (`StackingPopupDispatcherImpl.dispatchMouseEvent`). Which window is
                // active is known once that settles.
                return cx
                    .spawn(async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                        cx.update(|cx| {
                            if handle.update(cx, |_, window, _| !window.is_window_active()).unwrap_or(false) {
                                parent.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
                            }
                        });
                    })
                    .detach();
            }
            let back = move |_: &mut ListPopup, window: &mut Window, cx: &mut Context<ListPopup>| {
                window.activate_window();
                window.focus(&focus, cx);
            };
            handle.update(cx, back).ok();
        };
        let opened = handle.update(cx, |_, window, cx| Self::open_popup(popup, origin, window, on_close, cx));
        *next.borrow_mut() = opened.ok();
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// Closes the popup, as when it is dismissed (`JBPopup.cancel`).
    pub fn close(self, cx: &mut App) {
        if self.is_open() {
            self.popup.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
        }
    }

    /// The popup's window, once open.
    pub fn window(&self) -> Option<gpui::AnyWindowHandle> {
        self.handle.get().map(Into::into)
    }
}

/// `WizardPopup.STEP_X_PADDING`: a next step overlaps its parent by this much.
pub const STEP_X_PADDING: f32 = 2.;

type ClosedHandler = Box<dyn FnOnce(&mut App)>;
type ChainHandler = std::rc::Rc<dyn Fn(&PopupChain, usize, &ListPopupEvent, &mut App)>;

/// `WizardPopup.show`: a step that would leave the screen moves onto it, and goes to its parent's left
/// where it would then cover the parent.
fn step_origin(mut step: gpui::Bounds<Pixels>, parent: gpui::Bounds<Pixels>, screen: gpui::Bounds<Pixels>) -> Point<Pixels> {
    let padding = px(STEP_X_PADDING);
    crate::help_tooltip::move_to_fit(&mut step, screen);
    let inner = gpui::Bounds::new(
        gpui::point(parent.origin.x + padding, parent.origin.y),
        gpui::size(parent.size.width - 2. * padding, parent.size.height),
    );
    if inner.intersects(&step) {
        step.origin.x = (parent.origin.x - step.size.width - padding).max(screen.origin.x);
    }
    step.origin
}

/// Where a popup `size` large goes as the next step of a row `row_top` down its parent at `parent`.
pub fn step_position(parent: gpui::Bounds<Pixels>, row_top: Pixels, size: gpui::Size<f32>, cx: &App) -> Point<Pixels> {
    // The screen that the parent's center is on; a new window doesn't know its own.
    let screen = crate::popup_window::allowed_bounds_at(parent.center(), cx);
    let at = gpui::point(parent.origin.x + parent.size.width - px(STEP_X_PADDING), parent.origin.y + row_top);
    screen.map_or(at, |screen| step_origin(gpui::Bounds::new(at, size.map(px)), parent, screen))
}

/// Where a popup goes as the next step of the selected row, and its size.
fn step_place(
    parent: &gpui::Entity<ListPopup>,
    handle: gpui::WindowHandle<ListPopup>,
    popup: &gpui::Entity<ListPopup>,
    cx: &mut App,
) -> Option<(Point<Pixels>, gpui::Size<f32>)> {
    let row_top = parent.read(cx).selected_step_y(cx)?;
    let (bounds, size) = handle.update(cx, |_, window, cx| (window.bounds(), popup.read(cx).size_for_window(window, cx))).ok()?;
    let origin = step_position(bounds, px(row_top), size, cx);
    let opener = parent.read(cx).selected_id().map(|id| (parent.downgrade(), id));
    popup.update(cx, |popup, _| {
        popup.style.nested = true;
        popup.mouse.opener = opener;
    });
    // After the step before it is forgotten.
    let (parent, bounds) = (parent.clone(), gpui::Bounds::new(origin, size.map(px)));
    cx.defer(move |cx| parent.update(cx, |parent, _| parent.set_child(Some(bounds))));
    Some((origin, size))
}

struct ChainState {
    /// Each step's popup and its window, the root first (`WizardPopup` and its children).
    steps: Vec<(gpui::Entity<ListPopup>, Option<gpui::WindowHandle<ListPopup>>)>,
    closed: bool,
    owner: gpui::AnyWindowHandle,
    owned: Option<crate::popup_window::Owned>,
    on_event: Option<ChainHandler>,
    on_closed: Option<ClosedHandler>,
}

/// A list popup and the steps it opens (`ListPopupImpl` with `WizardPopup`'s children), each in a
/// window of its own: a step shows at its parent's right edge, overlapping it by
/// `STEP_X_PADDING`, level with the row that opened it. Escape or Left closes a step, back to its
/// parent; the chain closes once none of its windows is active.
#[derive(Clone)]
pub struct PopupChain(std::rc::Rc<std::cell::RefCell<ChainState>>);

impl PopupChain {
    /// Opens `popup` with its top left at `origin` on the screen. `on_event` hears each step's
    /// events, with the step's level (0 for the root); escaping a step is handled here.
    pub fn open(
        popup: gpui::Entity<ListPopup>,
        origin: Point<Pixels>,
        parent: &Window,
        on_event: impl Fn(&PopupChain, usize, &ListPopupEvent, &mut App) + 'static,
        on_closed: impl FnOnce(&mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        let chain = Self(std::rc::Rc::new(std::cell::RefCell::new(ChainState {
            steps: Vec::new(),
            closed: false,
            owner: parent.window_handle(),
            owned: Some(crate::popup_window::Owned::by(parent)),
            on_event: Some(std::rc::Rc::new(on_event)),
            on_closed: Some(Box::new(on_closed)),
        })));
        let size = popup.read(cx).size_for_window(parent, cx);
        chain.open_window(popup, origin, size, cx);
        chain
    }

    /// Opens a group's items, whose own groups open as next steps (`ActionGroupPopup`): `entries` gives the items of the group with
    /// an id, or of the first one, as they are. `perform` performs any other item; the popups stay open for a toggle as the
    /// option says.
    pub fn open_groups(
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        origin: Point<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        Self::open_groups_at(None, entries, move |_, _| origin, parent, perform, cx)
    }

    /// The same below a toolbar's button at `button` (`AbstractPopup.showUnderneathOf`), with items that are the view's own.
    /// The view keeps the popup in `popup`.
    pub fn open_groups_below<V: 'static>(
        button: &gpui::Bounds<Pixels>,
        entries: fn(&V, Option<&str>, &App) -> Vec<ListEntry>,
        perform: fn(&mut V, &str, &mut gpui::Context<V>),
        popup: fn(&mut V) -> &mut Option<Self>,
        window: &mut Window,
        cx: &mut gpui::Context<V>,
    ) {
        /// `AbstractPopup.pointUnderneathOf`.
        const X: f32 = 2.;
        let origin = window.bounds().origin + gpui::point(button.left() + px(X), button.bottom());
        let (shown, performed) = (cx.weak_entity(), cx.weak_entity());
        let entries = move |group: Option<&str>, cx: &App| shown.read_with(cx, |view, cx| entries(view, group, cx)).unwrap_or_default();
        let perform = move |id: SharedString, cx: &mut App| {
            performed.update(cx, |view, cx| perform(view, &id, cx)).ok();
        };
        // The popup asks the view for its items, once it is updated no longer.
        let view = cx.entity();
        window.defer(cx, move |window, cx| {
            let chain = Self::open_groups(entries, origin, window, perform, cx);
            view.update(cx, |view, _| *popup(view) = Some(chain));
        });
    }

    /// The same with a title, in the middle of `owner` on the screen (`showInCenterOf`).
    pub fn open_groups_over(
        title: SharedString,
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        owner: gpui::Bounds<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        let origin = move |size, cx: &App| crate::popup_window::centered(owner, size, cx);
        Self::open_groups_at(Some(title), entries, origin, parent, perform, cx)
    }

    /// The same with or without a title, wherever `origin` puts a popup of its size.
    pub fn open_groups_at(
        title: Option<SharedString>,
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        origin: impl FnOnce(gpui::Size<f32>, &App) -> Point<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        Self::open_groups_captioned((title, None), entries, origin, parent, perform, |_| {}, cx)
    }

    /// The same with a text under the first list (`setAdText`), and with `on_closed` told once all of it has closed.
    pub fn open_groups_with_ad(
        ad: SharedString,
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        origin: impl FnOnce(gpui::Size<f32>, &App) -> Point<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        on_closed: impl FnOnce(&mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        Self::open_groups_captioned((None, Some(ad)), entries, origin, parent, perform, on_closed, cx)
    }

    fn open_groups_captioned(
        (title, ad): (Option<SharedString>, Option<SharedString>),
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        origin: impl FnOnce(gpui::Size<f32>, &App) -> Point<Pixels>,
        parent: &Window,
        perform: impl Fn(SharedString, &mut App) + 'static,
        on_closed: impl FnOnce(&mut App) + 'static,
        cx: &mut App,
    ) -> Self {
        use gpui::AppContext as _;
        let (entries, perform) = (std::rc::Rc::new(entries), std::rc::Rc::new(perform));
        let performed = perform.clone();
        let step = move |group: Option<SharedString>, cx: &mut App| {
            let (shown, perform, now) = (entries(group.as_deref(), cx), performed.clone(), entries.clone());
            let (title, ad) = (title.clone().filter(|_| group.is_none()), ad.clone().filter(|_| group.is_none()));
            cx.new(|cx| {
                // `ActionPopupStep.isSpeedSearchEnabled`.
                let mut popup = ListPopup::new(title, shown, cx).with_speed_search().with_steps_on_hover();
                popup.ad_text = ad;
                popup.set_toggles(Toggles::new(move |id, cx| perform(id, cx), move |cx| Some(now(group.as_deref(), cx))));
                popup
            })
        };
        let first = step(None, cx);
        let size = first.read(cx).size_for_window(parent, cx);
        let origin = crate::popup_window::fitted(origin(size, cx), size, parent, cx);
        let on_event = move |chain: &Self, level: usize, event: &ListPopupEvent, cx: &mut App| {
            let (id, asks_for_step) = match event {
                ListPopupEvent::Chosen(id) => (id, false),
                ListPopupEvent::Step(id) => (id, true),
                ListPopupEvent::Hovered => return chain.close_steps(level + 1, cx),
                _ => return,
            };
            let popup = chain.step(level);
            let is_group = popup.is_some_and(|popup| {
                let of = |entry: &ListEntry| matches!(entry, ListEntry::Item(item) if item.id == *id && item.submenu);
                popup.read(cx).entries.iter().any(of)
            });
            if is_group || asks_for_step {
                let popup = step(Some(id.clone()), cx);
                chain.open_step(level, popup, cx);
            } else {
                chain.close(cx);
                perform(id.clone(), cx);
            }
        };
        Self::open(first, origin, parent, on_event, on_closed, cx)
    }

    /// Opens `popup` as the step of the item selected in the step at `level`, closing the steps
    /// after that level first.
    pub fn open_step(&self, level: usize, popup: gpui::Entity<ListPopup>, cx: &mut App) {
        self.close_steps(level + 1, cx);
        let Some((parent, Some(handle))) = self.0.borrow().steps.get(level).cloned() else { return };
        let Some((origin, size)) = step_place(&parent, handle, &popup, cx) else { return };
        self.open_window(popup, origin, size, cx);
    }

    fn open_window(&self, popup: gpui::Entity<ListPopup>, origin: Point<Pixels>, size: gpui::Size<f32>, cx: &mut App) {
        let origin = crate::popup_window::shown_at(origin, crate::popup_window::default_content_border(cx));
        let bounds = gpui::Bounds::new(origin, size.map(px));
        popup.update(cx, |popup, _| popup.screen_bounds = Some(bounds));
        let (level, owner) = {
            let mut state = self.0.borrow_mut();
            let owner = state.steps.last().and_then(|(_, window)| *window).map_or(state.owner, Into::into);
            state.steps.push((popup.clone(), None));
            (state.steps.len() - 1, owner)
        };
        let chain = self.clone();
        cx.subscribe(&popup, move |popup, event: &ListPopupEvent, cx| {
            if chain.0.borrow().closed {
                return;
            }
            match event {
                ListPopupEvent::Dismissed if level > 0 && popup.read(cx).closes_all => {
                    if let Some(root) = chain.step(0) {
                        root.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
                    }
                }
                // `WizardPopup.goBack`: a step closes back to its parent.
                ListPopupEvent::Dismissed if level > 0 => {
                    chain.close_steps(level, cx);
                    chain.focus_step(level - 1, cx);
                }
                _ => {
                    let handler = chain.0.borrow().on_event.clone();
                    if let Some(handler) = handler {
                        handler(&chain, level, event, cx);
                    }
                    if matches!(event, ListPopupEvent::Dismissed) {
                        chain.close(cx);
                    }
                }
            }
        })
        .detach();
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: true,
            kind: crate::popup_window::kind_in(Some(owner)),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let root = popup.clone();
        let chain = self.clone();
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            let border = crate::popup_window::default_border(cx);
            crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            root.update(cx, |_, cx| {
                // Clicking elsewhere closes the chain (`cancelOnClickOutside`), once focus has
                // settled outside all of its windows.
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        let chain = chain.clone();
                        cx.defer(move |cx| {
                            if !chain.any_active(cx) {
                                chain.close(cx);
                                cx.refresh_windows();
                            }
                        });
                    }
                })
                .detach();
            });
            let focus = root.focus_handle(cx);
            window.focus(&focus, cx);
            root
        });
        let chain = self.clone();
        cx.spawn(async move |cx| {
            let Ok(handle) = task.await else { return };
            let keep = {
                let mut state = chain.0.borrow_mut();
                let closed = state.closed;
                match state.steps.get_mut(level) {
                    Some(step) if !closed && step.0 == popup => {
                        step.1 = Some(handle);
                        true
                    }
                    _ => false,
                }
            };
            if !keep {
                cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()).ok());
            }
        })
        .detach();
    }

    fn any_active(&self, cx: &mut App) -> bool {
        let handles: Vec<_> = self.0.borrow().steps.iter().filter_map(|(_, handle)| *handle).collect();
        handles.into_iter().any(|handle| handle.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false))
    }

    fn focus_step(&self, level: usize, cx: &mut App) {
        let Some((popup, Some(handle))) = self.0.borrow().steps.get(level).cloned() else { return };
        // The window's root is the popup, so its focus is taken before the window is updated.
        let focus = popup.focus_handle(cx);
        handle
            .update(cx, |_, window, cx| {
                window.activate_window();
                window.focus(&focus, cx);
            })
            .ok();
    }

    /// Closes the steps from `level` on.
    pub fn close_steps(&self, level: usize, cx: &mut App) {
        if let Some(parent) = level.checked_sub(1).and_then(|level| self.step(level)) {
            // Its own update may be what closes them.
            cx.defer(move |cx| parent.update(cx, |parent, _| parent.set_child(None)));
        }
        let removed: Vec<_> = {
            let mut state = self.0.borrow_mut();
            let at = level.min(state.steps.len());
            state.steps.drain(at..).filter_map(|(_, handle)| handle).collect()
        };
        for handle in removed {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    /// Closes every step.
    pub fn close(&self, cx: &mut App) {
        let on_closed = {
            let mut state = self.0.borrow_mut();
            if state.closed {
                return;
            }
            state.closed = true;
            state.owned = None;
            state.on_event = None;
            state.on_closed.take()
        };
        self.close_steps(0, cx);
        if let Some(on_closed) = on_closed {
            on_closed(cx);
        }
    }

    pub fn is_open(&self) -> bool {
        !self.0.borrow().closed
    }

    /// The popup of the step at `level`.
    /// Where the first list is on the screen.
    pub fn first_bounds(&self, cx: &App) -> Option<gpui::Bounds<Pixels>> {
        self.step(0)?.read(cx).screen_bounds
    }

    /// Moves the first list to `origin` on the screen; the steps after it close.
    pub fn move_first(&self, origin: Point<Pixels>, cx: &mut App) {
        let Some((popup, Some(handle))) = self.0.borrow().steps.first().cloned() else { return };
        let Some(from) = popup.read(cx).screen_bounds else { return };
        let to = gpui::Bounds::new(crate::popup_window::shown_at(origin, crate::popup_window::default_content_border(cx)), from.size);
        self.close_steps(1, cx);
        cx.defer(move |cx| {
            let moved = handle.update(cx, |popup, window, cx| {
                if !crate::popup_window::is_placed_by_system(window, cx) {
                    crate::window_mouse::move_window(window, from, to, cx);
                    popup.screen_bounds = Some(to);
                }
            });
            moved.ok();
        });
    }

    pub fn step(&self, level: usize) -> Option<gpui::Entity<ListPopup>> {
        self.0.borrow().steps.get(level).map(|(popup, _)| popup.clone())
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn the_last_separator_before_an_item_shows() {
        let item = |id: &'static str| ListEntry::Item(ListItem::new(id, id));
        let header = |text: &'static str| ListEntry::Header(text.into());
        let shown = |entries: Vec<ListEntry>| {
            let name = |entry| match entry {
                ListEntry::Item(item) => item.id.to_string(),
                ListEntry::Separator => "-".into(),
                ListEntry::Header(text) => format!("[{text}]"),
            };
            trim_separators(entries).into_iter().map(name).collect::<Vec<_>>().join(" ")
        };
        let line = || ListEntry::Separator;
        assert_eq!(shown(vec![line(), item("a"), line(), line(), item("b"), line()]), "a - b");
        assert_eq!(shown(vec![header("A"), item("a"), line(), header("B"), item("b"), header("C")]), "[A] a [B] b");
        assert_eq!(shown(vec![item("a"), header("A"), line(), item("b")]), "a - b");
    }

    /// As large as IntelliJ's `ListPopupImpl` of a step without values.
    #[gpui::test]
    fn a_list_without_rows_has_room_for_ten(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (popup, mut cx) = cx.add_window_view(|_, cx| ListPopup::new(None, Vec::new(), cx));
        let cx = &mut cx;
        let titled = cx.update(|_, cx| cx.new(|cx| ListPopup::new(Some("Choose Language".into()), Vec::new(), cx)));
        let sizes = cx.update(|window, cx| [&popup, &titled].map(|popup| popup.read(cx).size(window, cx)));
        // A title takes the place of the inset at the top.
        let title = cx.update(|_, cx| TitlePanel::height(cx));
        assert_eq!(sizes, [gpui::size(256., 268.), gpui::size(256., 260. + title)]);
    }

    /// `WizardPopup.dispatch`: the numbers and mnemonics come before the speed search, until something is typed.
    #[gpui::test]
    fn a_number_chooses_before_it_is_searched(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let item = |id: &str| ListItem::new(id.to_owned(), id.to_owned());
        let entries = vec![
            ListEntry::Item(item("Version 1")),
            ListEntry::Item(item("Version 2").enabled(false)),
            ListEntry::Item(item("Close").mnemonic('X')),
        ];
        let style = ListStyle { numbering: Numbering::Digits, ..ListStyle::actions() };
        let (popup, mut cx) = cx.add_window_view(|_, cx| ListPopup::new(None, entries, cx).with_style(style));
        let cx = &mut cx;
        let chosen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let told = chosen.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&popup, move |_, event: &ListPopupEvent, _| {
                if let ListPopupEvent::Chosen(id) = event {
                    told.borrow_mut().push(id.to_string());
                }
            })
        });
        let mut press = |key: &str| {
            let keystroke =
                gpui::Keystroke { key: key.to_owned(), key_char: (key.len() == 1).then(|| key.to_owned()), ..Default::default() };
            cx.update(|window, cx| popup.update(cx, |popup, cx| popup.key(&keystroke, window, cx)));
            cx.run_until_parked();
            (chosen.take().join(","), popup.read_with(cx, |popup, _| popup.pattern().map(str::to_owned)))
        };
        assert_eq!(press("1"), ("Version 1".to_owned(), None));
        // That of an item that can't be chosen does nothing.
        assert_eq!(press("2"), (String::new(), None));
        assert_eq!(press("7"), (String::new(), Some("7".to_owned())));
        assert_eq!(press("backspace"), (String::new(), None));
        assert_eq!(press("v"), (String::new(), Some("v".to_owned())));
        assert_eq!(press("1"), (String::new(), Some("v1".to_owned())));
        press("backspace");
        press("backspace");
        press("c");
        // The third is still that when it is the only one left.
        assert_eq!(popup.read_with(cx, |popup, _| popup.mnemonic(0)), Some('3'));
    }

    #[gpui::test]
    fn an_open_popup_keeps_its_items(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let item = |id: &str| ListItem::new(id.to_owned(), id.to_owned());
        let group = |id: &str| ListEntry::Item(item(id).submenu(true));
        let before = vec![ListEntry::Item(item("Shown").toggle(true)), ListEntry::Separator, group("Where it is shown")];
        let (popup, mut cx) = cx.add_window_view(|_, cx| ListPopup::new(None, before, cx));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let size = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| popup.read(cx).size(window, cx));
        let was = size(cx);
        // The group has gone, and there is an item that the popup doesn't have.
        let now = vec![ListEntry::Item(item("Shown").toggle(false)), ListEntry::Item(item("Another"))];
        popup.update(cx, |popup, cx| popup.update_items(now, cx));
        popup.read_with(cx, |popup, _| {
            let [ListEntry::Item(shown), ListEntry::Separator, ListEntry::Item(place)] = popup.entries.as_slice() else {
                panic!("other items");
            };
            assert!(shown.enabled && shown.icon.is_none());
            assert!(!place.enabled);
            assert_eq!(popup.selected, Some(0));
        });
        assert_eq!(size(cx), was);
    }

    #[test]
    fn a_step_stays_on_the_screen_beside_its_parent() {
        let rect = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)));
        let screen = rect(0., 0., 1000., 800.);
        let parent = rect(100., 100., 200., 300.);
        assert_eq!(step_origin(rect(298., 150., 100., 60.), parent, screen), gpui::point(px(298.), px(150.)));
        let parent = rect(700., 100., 250., 300.);
        assert_eq!(step_origin(rect(948., 150., 100., 60.), parent, screen), gpui::point(px(598.), px(150.)));
    }
}
