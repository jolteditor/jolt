// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/intellij/IdeaPopupMenuUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaPopupMenuBorder.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuItemBorder.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuSeparatorUI.java
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/BegMenuItemUI.java
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/IdeaMenuUI.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionMenuItem.kt (toggle icons)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/LafManagerImpl.kt (OurPopupFactory.fixPopupLocation)
// - platform/platform-impl/src/com/intellij/ui/WindowRoundedCornersManager.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionUpdater.kt (expandGroupChild)
// - platform/platform-api/src/com/intellij/openapi/keymap/MacKeymapUtil.java (shortcut text)
// - platform/platform-api/src/com/intellij/openapi/ui/JBPopupMenu.java (menus taller than the screen)

//! A popup menu, as a right click shows one (`ActionPopupMenu`: a `JBPopupMenu` painted by
//! `IdeaPopupMenuUI`, its items by `BegMenuItemUI`, submenus by `IdeaMenuUI` and separators by
//! `DarculaMenuSeparatorUI`): rows of text with their shortcuts, an icon gutter that holds
//! toggles' checkmarks, submenus opening to the right, the mouse and the keyboard arming items.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Render, SharedString, Styled, Window, div, point, px,
};

mod filling;
mod mouse;

pub(crate) use mouse::owner_mouse;

use crate::badge::{AnyIcon, Badge};
use crate::keep_popup::{KeepPopup, Toggles};
use crate::mnemonic::Mnemonic;
use crate::text_metrics::{java_string_width, painter_string_width};
use crate::{ActiveTheme, FontMetrics, UiSettings, icon};

/// IdeaMenuUI.installDefaults delegates to BasicMenuUI, which sets JMenu's delay
/// before posting a submenu on mouse entry. Keyboard and click open it immediately.
const SUBMENU_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// `PopupMenu.borderInsets` (6, 1): above and below the items, and the border's width at the sides.
const POPUP_INSET_Y: f32 = 6.;
const POPUP_INSET_X: f32 = 1.;
/// `PopupMenu.borderCornerRadius`, the window's rounded corners (`WindowRoundedCornersManager`).
const CORNER_RADIUS: f32 = 8.;

/// WindowRoundedCornersManager.cornerRadius(RoundedWindow) uses IdeaPopupMenuUI.CORNER_RADIUS.
pub fn window_corner_radius(theme: &crate::Theme) -> gpui::Pixels {
    gpui::px(theme.int("PopupMenu.borderCornerRadius", CORNER_RADIUS as i32) as f32)
}
/// An item's height (`IdeaMenuUI.patchPreferredSize`: `List.rowHeight` and the selection's
/// outer insets).
fn item_height(cx: &App) -> f32 {
    f32::from(crate::current_theme::list::row_height(cx.theme())) + 2. * SELECTION_INSET_Y
}
/// An item's insets above and below it (`DarculaMenuItemBorder`: the selection's outer insets, its inner ones being 0 there).
const ITEM_INSET_Y: f32 = 1.;
/// The selection's insets and arc (`JBUI.CurrentTheme.PopupMenu.Selection` and `Menu.Selection`): the outer ones above and
/// below, the inner ones at the sides.
const SELECTION_INSET_Y: f32 = 1.;
const SELECTION_INNER_INSET_X: f32 = 6.;
const SELECTION_ARC: f32 = 8.;
/// `BegMenuItemUI`'s icon gutter (`MenuItem.maxGutterIconWidth`) and the gap after it and
/// between parts (`defaultTextIconGap`).
const GUTTER: f32 = 18.;
const GAP: f32 = 4.;
/// How a menu's items look.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ItemLook {
    /// Actions' items (`ActionMenuItem` with `BegMenuItemUI`).
    #[default]
    Action,
    /// The same in the menus of a menu bar, which `IdeaPopupMenuUI.isPartOfPopupMenu` tells apart from popup menus.
    MainMenu,
    /// Plain Swing items (`JPopupMenu.add(Action)`) on macOS, which keep the look and feel's own UI (`AquaMenuItemUI`) under
    /// IntelliJ's border: as tall as their text, and no highlight on the armed item.
    Aqua,
    /// The same elsewhere (`IdeaLaf`, a `MetalLookAndFeel` with `BasicMenuItemUI`): the armed item's whole row is highlighted.
    Basic,
}

impl ItemLook {
    /// How items look that a menu has beside IntelliJ's actions (`JPopupMenu.add(Action)`, a `JMenuItem`).
    pub const PLAIN: Self = if cfg!(target_os = "macos") { Self::Aqua } else { Self::Basic };

    /// A plain item's room before its icon and text, on macOS for a check mark, and after its text, for an arrow.
    fn plain_rooms(self) -> Option<(f32, f32)> {
        match self {
            Self::Action | Self::MainMenu => None,
            Self::Aqua => Some((16., 21.)),
            // The gap between the parts, and in front of the arrow, itself 4 pixels wide, and after it.
            Self::Basic => Some((GAP, 3. * GAP)),
        }
    }

    /// Where a plain item's text starts, after the insets and its icon. `BasicMenuItemUI` aligns the texts of a menu.
    fn plain_text_x(self, icon: &MenuIcon, entries: &[MenuEntry], cx: &App) -> f32 {
        let own = icon_width(icon, cx);
        let widest = || entries.iter().map(|entry| if let MenuEntry::Item(item) = entry { icon_width(&item.icon, cx) } else { 0. });
        let icon = if self == Self::Basic { widest().fold(own, f32::max) } else { own };
        self.plain_rooms().map_or(0., |(before, _)| before) + if icon > 0. { icon + GAP } else { 0. }
    }

    /// `BasicMenuItemUI.getPreferredMenuItemSize` makes both sizes of an item odd.
    fn preferred(self, size: f32) -> f32 {
        if self == Self::Basic && size % 2. == 0. { size + 1. } else { size }
    }

    fn height(self, cx: &App) -> f32 {
        match self {
            Self::Action | Self::MainMenu => item_height(cx),
            Self::Aqua | Self::Basic => {
                let theme = cx.theme();
                let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
                self.preferred(metrics.height as f32 + 2. * ITEM_INSET_Y)
            }
        }
    }
}

/// How wide an item's icon is, 0 without one.
fn icon_width(icon: &MenuIcon, cx: &App) -> f32 {
    match icon {
        MenuIcon::None | MenuIcon::Unchecked => 0.,
        MenuIcon::Checked => ICON_SIZE,
        MenuIcon::Path(path) | MenuIcon::Toggle { path, on: false } => jolt_icons::size(path).map_or(ICON_SIZE, |(width, _)| width),
        MenuIcon::Toggle { on: true, .. } => ICON_SIZE,
        MenuIcon::Badge(badge) => badge.width(cx, cx),
    }
}

/// A separator: its height, how far down its line is, and how far the line stays from the edges.
struct SeparatorLook {
    height: f32,
    stripe_indent: f32,
    with_to_edge: f32,
}

impl ItemLook {
    /// `outerInsets` at the sides.
    fn selection_inset(self) -> f32 {
        if self == Self::MainMenu { 4. } else { 7. }
    }

    /// An item's insets at the sides (`DarculaMenuItemBorder`): the selection's inner and outer ones.
    fn item_inset(self) -> f32 {
        SELECTION_INNER_INSET_X + self.selection_inset()
    }

    /// `DarculaMenuSeparatorUI`: the theme's `PopupMenuSeparator` in a popup menu, `DarculaSeparatorUI`'s own in the main menu.
    fn separator(self) -> SeparatorLook {
        match self {
            Self::MainMenu => SeparatorLook { height: 3., stripe_indent: 1., with_to_edge: 0. },
            _ => SeparatorLook { height: 9., stripe_indent: 4., with_to_edge: 10. },
        }
    }
}

/// The icons: toggles' checkmarks (`LafIconLookup` "checkmark") and the submenu arrow
/// (`AllIcons.Icons.Ide.MenuArrow`, the New UI's chevron).
const ICON_SIZE: f32 = 16.;
const ARROW: &str = "expui/general/chevronRight.svg";
/// `Menu.submenuPopupOffsetX` and `Menu.submenuPopupOffsetY` of the base look and feel: Aqua's on
/// macOS, Metal's (`IdeaLaf`) elsewhere.
#[cfg(target_os = "macos")]
const SUBMENU_OFFSET: (f32, f32) = (0., -4.);
#[cfg(not(target_os = "macos"))]
const SUBMENU_OFFSET: (f32, f32) = (-4., -3.);

/// An entry of a menu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Item(MenuItem),
    Separator,
    /// A separator with a caption (`Utils.createSeparator` with a text), whose line is left out at the top.
    Header(SharedString),
}

/// An item: the action it runs, its text and shortcut, and its icon, or the entries of its
/// submenu.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub id: SharedString,
    pub text: SharedString,
    pub shortcut: Option<SharedString>,
    pub enabled: bool,
    pub icon: MenuIcon,
    pub submenu: Option<Vec<MenuEntry>>,
    /// An icon after the text, such as a [`Badge`] (`ActionUtil.SECONDARY_ICON`).
    pub second_icon: Option<AnyIcon>,
    /// The letter that chooses it, underlined where menus show them.
    pub mnemonic: Option<Mnemonic>,
    /// Shown but not working yet (`crate::unported`): the row carries the unported mark.
    pub unported: bool,
}

impl MenuItem {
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
            enabled: true,
            icon: MenuIcon::None,
            submenu: None,
            second_icon: None,
            mnemonic: None,
            unported: false,
        }
    }

    /// The place of its mnemonic's letter in its text, where menus underline them.
    fn mnemonic_index(&self, cx: &App) -> Option<usize> {
        let mnemonic = self.mnemonic.as_ref().filter(|_| UiSettings::get(cx).mnemonics_in_menus)?;
        mnemonic.index_in(&self.text)
    }
}

/// An item's icon, in the gutter (`BegMenuItemUI.getCheckIcon`: an icon no wider than the gutter
/// is painted centered in it).
#[derive(Clone, Debug, PartialEq)]
pub enum MenuIcon {
    None,
    /// A toggle that is off: an empty icon, which keeps the gutter.
    Unchecked,
    /// A toggle that is on: the checkmark.
    Checked,
    /// A toggle with an icon of its own, in a frame if it is on. Context menus show check marks instead (`ToggleAction.update`), and so
    /// do menus without icons.
    Toggle {
        path: SharedString,
        on: bool,
    },
    Path(SharedString),
    /// A word in a pill.
    Badge(Badge),
}

impl MenuIcon {
    /// A toggle without an icon of its own.
    pub fn toggle(on: bool) -> Self {
        if on { Self::Checked } else { Self::Unchecked }
    }

    /// Whether a toggle is on; none for what isn't one.
    pub fn state(&self) -> Option<bool> {
        match self {
            Self::Checked => Some(true),
            Self::Unchecked => Some(false),
            Self::Toggle { on, .. } => Some(*on),
            Self::None | Self::Path(_) | Self::Badge(_) => None,
        }
    }
}

/// The frame of a toggle's own icon, which is at `x` in its item (`PoppedIcon`). It begins at the item's corner instead of the icon's, as
/// high as wide, and what is below the item is cut off. A disabled icon is a picture of its own, with the frame around it.
fn toggle_frame(x: f32, item_height: f32, enabled: bool, theme: &crate::Theme) -> gpui::Div {
    // The Islands themes have no color for its border (`ActionButton.hoverBorderColor`).
    let color = crate::current_theme::action_button::hover_background(theme);
    let frame = div().absolute().rounded(crate::current_theme::button_radius(theme));
    if !enabled {
        let top = ((item_height - ICON_SIZE) / 2.).floor();
        return frame.left(px(x)).top(px(top)).size(px(ICON_SIZE)).bg(crate::color_util::grayed(color, theme));
    }
    let size = ICON_SIZE + 2. * x;
    div().absolute().top_0().left_0().w(px(size)).h(px(item_height)).overflow_hidden().child(frame.size(px(size)).bg(color))
}

impl From<AnyIcon> for MenuIcon {
    fn from(icon: AnyIcon) -> Self {
        match icon {
            AnyIcon::File(path) => Self::Path(path),
            AnyIcon::Badge(badge) => Self::Badge(badge),
        }
    }
}

/// The IDE's action groups as menu entries (`ActionManager`): the registry's texts and the
/// keymap's shortcuts and the actions' icons, every item disabled until whoever shows the menu
/// presents its actions (`AnAction.update`).
#[derive(Clone)]
pub struct ActionGroups(pub std::rc::Rc<GroupEntries>);

/// A group's entries by its id, with the texts its actions override at a place.
pub type GroupEntries = dyn Fn(&str, Option<&str>) -> Vec<MenuEntry>;

impl gpui::Global for ActionGroups {}

impl ActionGroups {
    /// The entries of a group, or none when the app has not set the groups.
    pub fn entries(group: &str, cx: &App) -> Vec<MenuEntry> {
        cx.try_global::<Self>().map(|groups| (groups.0)(group, None)).unwrap_or_default()
    }

    /// The entries of a group shown at `place` (an `ActionPlaces` value): the texts its actions
    /// override there (`<override-text place>`).
    pub fn entries_at(group: &str, place: &str, cx: &App) -> Vec<MenuEntry> {
        cx.try_global::<Self>().map(|groups| (groups.0)(group, Some(place))).unwrap_or_default()
    }
}

/// An action's state now (`AnAction.update`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionState {
    /// `Presentation.isEnabled`, and visible.
    pub enabled: bool,
    /// `Toggleable.isSelected`.
    pub selected: bool,
}

type StateOfAction = std::rc::Rc<dyn Fn(&str, &str, &App) -> ActionState>;

/// The state of an action by its id and text.
#[derive(Clone)]
pub struct ActionAvailability {
    /// For lists of actions such as Find Action's: what it can do in the window they were opened over.
    pub in_lists: StateOfAction,
    /// For toolbars: what it can do where the focus is.
    pub in_toolbars: StateOfAction,
}

impl gpui::Global for ActionAvailability {}

impl ActionAvailability {
    /// The action's state; disabled when the app has not said.
    pub fn state(id: &str, text: &str, cx: &App) -> ActionState {
        cx.try_global::<Self>().map(|availability| (availability.in_lists)(id, text, cx)).unwrap_or_default()
    }

    /// The same of an action in a toolbar.
    pub fn in_toolbar(id: &str, text: &str, cx: &App) -> ActionState {
        cx.try_global::<Self>().map(|availability| (availability.in_toolbars)(id, text, cx)).unwrap_or_default()
    }
}

/// Told of an action before it is performed (`AnActionListener.beforeActionPerformed`): its id, and its text where it was chosen.
/// Menus and buttons tell it of theirs; those that are no actions of the platform may be among them.
#[derive(Clone)]
pub struct ActionListener(pub std::rc::Rc<dyn Fn(&str, Option<SharedString>, &mut App)>);

impl gpui::Global for ActionListener {}

impl ActionListener {
    pub fn before(id: &str, text: Option<SharedString>, cx: &mut App) {
        if let Some(listener) = cx.try_global::<Self>().cloned() {
            (listener.0)(id, text, cx);
        }
    }
}

/// The keymap's shortcuts of an action as popups show them, for lists built outside the action groups.
#[derive(Clone)]
pub struct ActionShortcuts(pub std::rc::Rc<dyn Fn(&str) -> Vec<SharedString>>);

impl gpui::Global for ActionShortcuts {}

impl ActionShortcuts {
    /// The first shortcut of the action `id` (`KeymapUtil.getFirstKeyboardShortcutText`), if it has one and the app has set the
    /// keymap.
    pub fn text(id: &str, cx: &App) -> Option<SharedString> {
        cx.try_global::<Self>().and_then(|shortcuts| (shortcuts.0)(id).into_iter().next())
    }

    /// All its shortcuts.
    pub fn every(id: &str, cx: &App) -> Vec<SharedString> {
        cx.try_global::<Self>().map(|shortcuts| (shortcuts.0)(id)).unwrap_or_default()
    }

    /// All its shortcuts in one text (`KeymapUtil.getShortcutsText`), if it has any.
    pub fn all(id: &str, cx: &App) -> Option<SharedString> {
        let texts = Self::every(id, cx);
        (!texts.is_empty()).then(|| texts.join(" ").into())
    }
}

/// The keys, each apart ([`crate::keymap_text::text_keys`]), of the shortcut that texts name for an action
/// (`ShortcutsRenderingUtil.getShortcutByActionId`), if it has one.
#[derive(Clone)]
pub struct ActionTextKeys(pub std::rc::Rc<dyn Fn(&str) -> Option<Vec<SharedString>>>);

impl gpui::Global for ActionTextKeys {}

impl ActionTextKeys {
    pub fn keys(id: &str, cx: &App) -> Option<Vec<SharedString>> {
        cx.try_global::<Self>().and_then(|keys| (keys.0)(id))
    }
}

/// The text of an action's first mouse shortcut (`KeymapUtil.getMouseShortcutText`).
#[derive(Clone)]
pub struct ActionClickTexts(pub std::rc::Rc<dyn Fn(&str) -> Option<String>>);

impl gpui::Global for ActionClickTexts {}

impl ActionClickTexts {
    pub fn text(id: &str, cx: &App) -> Option<String> {
        cx.try_global::<Self>().and_then(|texts| (texts.0)(id))
    }
}

/// The actions that a click of a mouse button with some keys down performs (`Keymap.getActionIds`).
#[derive(Clone)]
pub struct ActionClicks(pub ActionsOfClick);

/// The actions by the keys, the button and the count of clicks.
pub type ActionsOfClick = std::rc::Rc<dyn Fn(gpui::Modifiers, gpui::MouseButton, u8) -> Vec<String>>;

impl gpui::Global for ActionClicks {}

impl ActionClicks {
    pub fn actions(modifiers: gpui::Modifiers, button: gpui::MouseButton, clicks: u8, cx: &App) -> Vec<String> {
        cx.try_global::<Self>().map(|actions| (actions.0)(modifiers, button, clicks)).unwrap_or_default()
    }
}

/// Each one-stroke shortcut of an action, in gpui's keystroke syntax.
#[derive(Clone)]
pub struct ActionKeystrokes(pub std::rc::Rc<dyn Fn(&str) -> Vec<String>>);

impl gpui::Global for ActionKeystrokes {}

impl ActionKeystrokes {
    /// The one-stroke shortcuts of the action `id`.
    pub fn of(id: &str, cx: &App) -> Vec<gpui::Keystroke> {
        let Some(strokes) = cx.try_global::<Self>() else { return Vec::new() };
        let os = if cfg!(target_os = "macos") {
            gpui::OperatingSystem::Mac
        } else if cfg!(target_os = "windows") {
            gpui::OperatingSystem::Windows
        } else {
            gpui::OperatingSystem::Linux
        };
        (strokes.0)(id).iter().filter_map(|text| gpui::Keystroke::parse_with_os(text, os).ok()).collect()
    }

    /// Whether `keystroke` is one of the action `id`'s shortcuts.
    pub fn matches(id: &str, keystroke: &gpui::Keystroke, cx: &App) -> bool {
        Self::of(id, cx).iter().any(|stroke| stroke.modifiers == keystroke.modifiers && stroke.key == keystroke.key)
    }
}

/// An action as lists of all actions show it: its text without its mnemonic, its icon's path and
/// its first shortcut.
#[derive(Clone)]
pub struct CatalogAction {
    pub id: SharedString,
    pub text: SharedString,
    pub description: Option<SharedString>,
    pub icon: Option<SharedString>,
    pub shortcut: Option<SharedString>,
    /// The groups it is in ("View | Active Editor").
    pub group: Option<SharedString>,
    /// Whether it turns something on and off (`ToggleAction`).
    pub toggle: bool,
}

/// Every registered action (`ActionManager.getActionIdList`), but groups and those without a text.
#[derive(Clone)]
pub struct ActionCatalog(pub std::rc::Rc<dyn Fn() -> Vec<CatalogAction>>);

impl gpui::Global for ActionCatalog {}

impl ActionCatalog {
    pub fn actions(cx: &App) -> Vec<CatalogAction> {
        cx.try_global::<Self>().map(|catalog| (catalog.0)()).unwrap_or_default()
    }
}

/// Actions' texts for buttons and tooltips built outside the action groups: an action's text at a
/// place (`Presentation.getText` after `applyTextOverride`), without its mnemonic, and messages of
/// the bundles their code takes texts from.
#[derive(Clone)]
pub struct ActionTexts {
    pub text: ActionTextLookup,
    pub description: ActionDescriptionLookup,
    pub message: MessageLookup,
}

/// An action's text at a place, by its id.
pub type ActionTextLookup = std::rc::Rc<dyn Fn(&str, Option<&str>) -> Option<SharedString>>;
/// An action's description, by its id.
pub type ActionDescriptionLookup = std::rc::Rc<dyn Fn(&str) -> Option<SharedString>>;
/// A bundle's message, by the bundle's name and the key.
pub type MessageLookup = std::rc::Rc<dyn Fn(&str, &str) -> Option<SharedString>>;

impl gpui::Global for ActionTexts {}

impl ActionTexts {
    /// The text of the action `id` at `place`, if the app has set the registry.
    pub fn text(id: &str, place: Option<&str>, cx: &App) -> Option<SharedString> {
        cx.try_global::<Self>().and_then(|texts| (texts.text)(id, place))
    }

    pub fn description(id: &str, cx: &App) -> Option<SharedString> {
        cx.try_global::<Self>().and_then(|texts| (texts.description)(id))
    }

    /// The message `key` of `bundle` (`messages.ActionsBundle`), its `{0}`, `{1}`... replaced by
    /// `args` (`MessageFormat`).
    pub fn message(bundle: &str, key: &str, args: &[&str], cx: &App) -> Option<SharedString> {
        let text = cx.try_global::<Self>().and_then(|texts| (texts.message)(bundle, key))?;
        Some(format_message(&text, args).into())
    }
}

/// `MessageFormat.format` for the patterns bundles use: `{N}`, and `{N,choice,1#one|2#more}`
/// (the last choice whose limit the number reaches, else the first; `<` for strictly above);
/// `''` is a quote.
pub fn format_message(pattern: &str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        // The argument's closing brace, past any nested ones in a choice.
        let mut depth = 0;
        let Some(close) = rest[open..].char_indices().find_map(|(i, c)| {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(open + i);
                    }
                }
                _ => {}
            }
            None
        }) else {
            break;
        };
        let inner = &rest[open + 1..close];
        let mut parts = inner.splitn(3, ',');
        let index = parts.next().and_then(|n| n.trim().parse::<usize>().ok());
        let arg = index.and_then(|i| args.get(i)).copied();
        match (parts.next().map(str::trim), parts.next(), arg) {
            (Some("choice"), Some(choices), Some(arg)) => {
                let value: f64 = arg.parse().unwrap_or(0.);
                let mut chosen = None;
                for choice in choices.split('|') {
                    let (limit, text, strict) = match (choice.find('#'), choice.find('<')) {
                        (Some(i), _) => (&choice[..i], &choice[i + 1..], false),
                        (None, Some(i)) => (&choice[..i], &choice[i + 1..], true),
                        _ => continue,
                    };
                    let limit: f64 = limit.trim().parse().unwrap_or(0.);
                    if chosen.is_none() || (if strict { value > limit } else { value >= limit }) {
                        chosen = Some(text);
                    }
                }
                out.push_str(&format_message(chosen.unwrap_or(""), args));
            }
            (_, _, Some(arg)) => out.push_str(arg),
            _ => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out.replace("''", "'")
}

#[cfg(test)]
mod format_tests {
    use super::format_message;

    #[test]
    fn formats_choices_and_arguments() {
        assert_eq!(format_message("Delete {0,choice,1#Branch|2#Branches}", &["0"]), "Delete Branch");
        assert_eq!(format_message("Delete {0,choice,1#Branch|2#Branches}", &["3"]), "Delete Branches");
        assert_eq!(format_message("{0, choice, 1#{0} space|2#{0} spaces}", &["4"]), "4 spaces");
        assert_eq!(format_message("File Encoding: {0}", &["UTF-8"]), "File Encoding: UTF-8");
        assert_eq!(format_message("style=''none''", &[]), "style='none'");
    }
}

pub enum PopupMenuEvent {
    /// An enabled item without a submenu was chosen.
    Chosen(SharedString),
    /// The menu closed without a choice.
    Dismissed,
}

thread_local! {
    /// The popup menus made, for `describe_open`.
    static OPEN_MENUS: std::cell::RefCell<Vec<gpui::WeakEntity<PopupMenu>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Chooses the enabled item `id` (at any depth, without a submenu) in the newest popup menu that
/// holds it, or list popup if none does, as a click on it does, for development tools; whether one was found.
pub fn choose_open(id: &str, cx: &mut App) -> bool {
    fn find(entries: &[MenuEntry], id: &str) -> Option<SharedString> {
        entries.iter().find_map(|entry| match entry {
            MenuEntry::Item(item) if item.id.as_ref() == id && item.enabled && item.submenu.is_none() => Some(item.text.clone()),
            MenuEntry::Item(item) => item.submenu.as_ref().and_then(|children| find(children, id)),
            MenuEntry::Separator | MenuEntry::Header(_) => None,
        })
    }
    let menus = OPEN_MENUS.with_borrow(|menus| menus.iter().filter_map(|menu| menu.upgrade()).collect::<Vec<_>>());
    let Some((menu, text)) = menus.into_iter().rev().find_map(|menu| find(&menu.read(cx).entries, id).map(|text| (menu, text))) else {
        return crate::list_popup::choose_open(id, cx);
    };
    let id = SharedString::from(id.to_owned());
    ActionListener::before(&id, Some(text), cx);
    menu.update(cx, |_, cx| cx.emit(PopupMenuEvent::Chosen(id)));
    true
}

/// Whether a popup menu shows (`MenuSelectionManager.getSelectedPath`).
pub fn is_any_open(cx: &App) -> bool {
    OPEN_MENUS.with_borrow(|menus| menus.iter().any(|menu| menu.upgrade().is_some_and(|menu| !menu.read(cx).is_closed)))
}

/// Where the popup menus that show were asked for, for development tools.
pub fn open_places(cx: &App) -> Vec<Point<Pixels>> {
    let menus = OPEN_MENUS.with_borrow(|menus| menus.iter().filter_map(|menu| menu.upgrade()).collect::<Vec<_>>());
    menus.iter().map(|menu| menu.read(cx)).filter(|menu| !menu.is_closed).map(|menu| menu.position).collect()
}

/// Closes the popup menus that are open, and says whether there were any.
pub(crate) fn dismiss_open(cx: &mut App) -> bool {
    let menus = OPEN_MENUS.with_borrow(|menus| menus.iter().filter_map(|menu| menu.upgrade()).collect::<Vec<_>>());
    for menu in &menus {
        menu.update(cx, |_, cx| cx.emit(PopupMenuEvent::Dismissed));
    }
    !menus.is_empty()
}

/// The entries of the popup menus and list popups that are alive (shown, or kept by a view until it
/// shows another), oldest first, for development tools: one line per entry, indented by submenu
/// depth, as `TEXT[ >]\t[SHORTCUT]\t(disabled,checked,unported)\t#ID`, `---` for a separator.
pub fn describe_open(cx: &App) -> Vec<String> {
    let mut out = Vec::new();
    for menu in OPEN_MENUS.with_borrow(|menus| menus.iter().filter_map(|menu| menu.upgrade()).collect::<Vec<_>>()) {
        let mut text = String::new();
        describe(&menu.read(cx).entries, 0, &mut text);
        out.push(text);
    }
    out.extend(crate::list_popup::describe_open(cx));
    out
}

/// The entries' lines (see `describe_open`), those of a submenu at `depth`.
pub fn describe(entries: &[MenuEntry], depth: usize, out: &mut String) {
    for entry in entries {
        let indent = "  ".repeat(depth);
        match entry {
            MenuEntry::Separator => out.push_str(&format!("{indent}---\n")),
            MenuEntry::Header(text) => out.push_str(&format!("{indent}--- {text}\n")),
            MenuEntry::Item(item) => {
                let mut flags = Vec::new();
                if !item.enabled {
                    flags.push("disabled");
                }
                if item.icon.state() == Some(true) {
                    flags.push("checked");
                }
                if item.unported {
                    flags.push("unported");
                }
                out.push_str(&describe_line(&indent, &item.text, item.submenu.is_some(), item.shortcut.as_deref(), &flags, &item.id));
                if let Some(children) = &item.submenu {
                    describe(children, depth + 1, out);
                }
            }
        }
    }
}

/// A line of `describe_open`.
pub(crate) fn describe_line(indent: &str, text: &str, submenu: bool, shortcut: Option<&str>, flags: &[&str], id: &str) -> String {
    let mut line = format!("{indent}{text}{}", if submenu { " >" } else { "" });
    if let Some(shortcut) = shortcut.filter(|shortcut| !shortcut.is_empty()) {
        line.push_str(&format!("\t[{shortcut}]"));
    }
    if !flags.is_empty() {
        line.push_str(&format!("\t({})", flags.join(",")));
    }
    line.push_str(&format!("\t#{id}\n"));
    line
}

/// A popup menu and the state of its open submenus.
pub struct PopupMenu {
    entries: Vec<MenuEntry>,
    /// Where it was asked to show, in the window.
    position: Point<Pixels>,
    /// The armed item of each open level: the menu, then the submenu of the armed item of the
    /// level before.
    armed: Vec<Option<usize>>,
    /// Dropping the task cancels the pending open when the pointer or keyboard moves on.
    pending_submenu: Option<gpui::Task<()>>,
    /// The open levels' windows, in order.
    windows: Vec<LevelWindow>,
    /// How far each open level is scrolled (`JBPopupMenu.MyLayout.myShift`).
    shifts: Vec<f32>,
    /// While the mouse at an edge scrolls a level.
    edge_scroll: Option<EdgeScroll>,
    wheel: crate::wheel::Wheel,
    look: ItemLook,
    /// The menu bar's item it is the menu of, in the window.
    bar_item: Option<gpui::Bounds<Pixels>>,
    /// Keeps the menu open for its toggles.
    pub(crate) toggles: Option<Toggles<MenuEntry>>,
    /// See [`ContextMenu::follow_mouse`].
    on_mouse_move: Option<std::rc::Rc<dyn Fn(Point<Pixels>, &mut App)>>,
    mouse: mouse::MenuMouse,
    /// While it shows.
    hover_rest: Option<crate::hover_rest::HoverRest>,
    /// What goes on being hovered beside the menu.
    pub(crate) spared: Option<gpui::Bounds<Pixels>>,
    is_closed: bool,
}

/// How near to its edge the mouse scrolls a menu taller than the screen, how far at once and how often
/// (`JBPopupMenu.MyLayout.actionPerformed`, its timer).
const EDGE: f32 = 10.;
const EDGE_STEP: f32 = 5.;
const EDGE_PERIOD: std::time::Duration = std::time::Duration::from_millis(40);
/// How far a turn of the wheel scrolls one (`JBPopupMenu.processMouseWheelEvent`).
const WHEEL_STEP: f32 = 10.;
/// How many lines fade out where a menu goes on (`MyLayout.dim`).
const FADED_LINES: usize = 10;

/// A level that the mouse scrolls, and by how much at once, until its task is dropped.
struct EdgeScroll {
    level: usize,
    step: f32,
    _task: gpui::Task<()>,
}

/// Where a key that a menu of a menu bar has no use for goes: to the menu beside it (`BasicPopupMenuUI`'s `selectChild` and
/// `selectParent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarStep {
    Next,
    Previous,
}

impl EventEmitter<PopupMenuEvent> for PopupMenu {}

impl PopupMenu {
    /// A menu to show at a window position, as a click shows one.
    pub fn new(entries: Vec<MenuEntry>, position: Point<Pixels>, cx: &mut Context<Self>) -> Self {
        OPEN_MENUS.with_borrow_mut(|menus| {
            menus.retain(|menu| menu.upgrade().is_some());
            menus.push(cx.weak_entity());
        });
        cx.on_release(Self::close_windows).detach();
        cx.observe_self(Self::close_left_levels).detach();
        let entries = tidy(shown_icons(entries, cx), false);
        Self {
            entries,
            position,
            armed: vec![None],
            pending_submenu: None,
            windows: Vec::new(),
            shifts: Vec::new(),
            edge_scroll: None,
            wheel: Default::default(),
            look: ItemLook::default(),
            bar_item: None,
            toggles: None,
            on_mouse_move: None,
            mouse: Default::default(),
            hover_rest: None,
            spared: None,
            is_closed: false,
        }
    }

    /// Closes the menu for good. Without that its windows go with the menu, which the last frame holds.
    fn close_windows(&mut self, cx: &mut App) {
        self.is_closed = true;
        self.hover_rest = None;
        self.pending_submenu = None;
        for window in self.windows.drain(..) {
            window.close(cx);
        }
    }

    /// The menu of the menu bar's item at `item`, with its first or last entry armed if asked.
    pub(crate) fn of_bar(entries: Vec<MenuEntry>, item: gpui::Bounds<Pixels>, arm: Option<ArmAt>, cx: &mut Context<Self>) -> Self {
        let entries = tidy(shown_icons(entries, cx), true);
        let menu = Self::new(Vec::new(), item.origin, cx);
        let mut menu = Self { entries, look: ItemLook::MainMenu, bar_item: Some(item), ..menu };
        menu.armed[0] = match arm {
            // `MenuElement.getSubElements`: the first item, enabled or not.
            Some(ArmAt::First) => menu.entries.iter().position(|entry| matches!(entry, MenuEntry::Item(_))),
            Some(ArmAt::FirstEnabled) => menu.navigable(0).first().copied(),
            Some(ArmAt::LastEnabled) => menu.navigable(0).last().copied(),
            None => None,
        };
        menu
    }

    /// Shows other entries in the open menu (`Utils.updateMenuItems`), with the same items armed while they are there.
    fn set_entries(&mut self, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.entries = tidy(shown_icons(entries, cx), self.look == ItemLook::MainMenu);
        let is_item = |entries: &[MenuEntry], index: usize| matches!(entries.get(index), Some(MenuEntry::Item(_)));
        let kept = (0..self.armed.len()).take_while(|&level| self.level_entries(level).is_some()).count();
        self.armed.truncate(kept.max(1));
        let level = self.armed.len() - 1;
        if self.armed[level].is_some_and(|index| !self.level_entries(level).is_some_and(|entries| is_item(entries, index))) {
            self.armed[level] = None;
        }
        cx.notify();
    }

    /// The mouse left the item that it was over: it is disarmed (`BasicMenuItemUI`'s `mouseExited`), unless it has a submenu, which
    /// still opens (`BasicMenuUI`'s).
    fn mouse_out(&mut self, cx: &mut Context<Self>) {
        let level = self.armed.len() - 1;
        let Some(index) = self.armed[level] else { return };
        if !self.is_group(level, index) {
            self.armed[level] = None;
            cx.notify();
        }
    }

    /// Whether an entry opens a submenu.
    fn is_group(&self, level: usize, index: usize) -> bool {
        let entry = self.level_entries(level).and_then(|entries| entries.get(index));
        matches!(entry, Some(MenuEntry::Item(MenuItem { submenu: Some(_), enabled: true, .. })))
    }

    /// Whether an entry of the menu is armed.
    pub(crate) fn has_armed(&self) -> bool {
        self.armed[0].is_some()
    }

    /// The entries of a level: the menu's, or those of the armed submenu of the level before.
    fn level_entries(&self, level: usize) -> Option<&[MenuEntry]> {
        let mut entries: &[MenuEntry] = &self.entries;
        for armed in self.armed.iter().take(level) {
            match entries.get((*armed)?) {
                Some(MenuEntry::Item(MenuItem { submenu: Some(children), .. })) => entries = children,
                _ => return None,
            }
        }
        Some(entries)
    }

    /// Arm immediately. Only the submenu waits for the mouse to rest on the item
    /// (IdeaMenuUI inherits BasicMenuUI's mouseEntered and setupPostTimer), or opens at once under a dragged mouse
    /// (`menuDragMouseDragged`).
    fn hover_item(&mut self, level: usize, index: usize, dragging: bool, cx: &mut Context<Self>) {
        let Some(&armed) = self.armed.get(level) else { return };
        let is_group = self.is_group(level, index);
        if dragging && is_group {
            if armed != Some(index) || self.armed[level + 1..] != [None] {
                self.open_submenu(level, index, cx);
            }
            return;
        }
        if armed == Some(index) {
            // Back from its submenu, which stays.
            if self.armed.len() > level + 1 {
                self.mouse_out(cx);
            }
            return;
        }
        self.pending_submenu = None;
        self.armed.truncate(level + 1);
        self.armed[level] = Some(index);
        if is_group {
            self.open_submenu_later(cx);
        }
        cx.notify();
    }

    fn open_submenu(&mut self, level: usize, index: usize, cx: &mut Context<Self>) {
        self.pending_submenu = None;
        self.armed.truncate(level + 1);
        self.armed[level] = Some(index);
        self.armed.push(None);
        cx.notify();
    }

    /// Opens the submenu of the deepest armed item in a while (`setupPostTimer`).
    fn open_submenu_later(&mut self, cx: &mut Context<Self>) {
        self.pending_submenu = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUBMENU_DELAY).await;
            this.update(cx, |menu, cx| {
                menu.armed.push(None);
                cx.notify();
            })
            .ok();
        }));
    }

    fn shift(&self, level: usize) -> f32 {
        self.shifts.get(level).copied().unwrap_or_default()
    }

    /// How far a level that is taller than its window can be scrolled.
    fn max_shift(&self, level: usize, cx: &App) -> f32 {
        let (Some(window), Some(entries)) = (self.windows.get(level), self.level_entries(level)) else { return 0. };
        (level_height(entries, self.look, cx) - f32::from(window.place.bounds.size.height)).max(0.)
    }

    /// `updateShift`, which closes the submenus.
    fn scroll_level(&mut self, level: usize, by: f32, cx: &mut Context<Self>) {
        let shift = (self.shift(level) + by).clamp(0., self.max_shift(level, cx));
        if shift == self.shift(level) {
            return;
        }
        if self.shifts.len() <= level {
            self.shifts.resize(level + 1, 0.);
        }
        self.shifts[level] = shift;
        self.pending_submenu = None;
        self.armed.truncate(level + 1);
        cx.notify();
    }

    /// The mouse is at `y` in a level's window: near an edge it scrolls the level (`actionPerformed`).
    fn mouse_at_edge(&mut self, level: usize, y: f32, cx: &mut Context<Self>) {
        let height = self.windows.get(level).map_or(0., |window| f32::from(window.place.bounds.size.height));
        let step = match y {
            y if (y - height).abs() < EDGE => EDGE_STEP,
            y if y.abs() < EDGE => -EDGE_STEP,
            _ => {
                self.edge_scroll = None;
                return;
            }
        };
        if self.edge_scroll.as_ref().is_some_and(|scroll| scroll.level == level && scroll.step == step) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EDGE_PERIOD).await;
                if this.update(cx, |menu, cx| menu.scroll_level(level, step, cx)).is_err() {
                    return;
                }
            }
        });
        self.edge_scroll = Some(EdgeScroll { level, step, _task: task });
    }

    /// `clicked` has the modifiers of a click; none for a key.
    fn choose(&mut self, level: usize, index: usize, clicked: Option<gpui::Modifiers>, cx: &mut Context<Self>) {
        let Some(MenuEntry::Item(item)) = self.level_entries(level).and_then(|entries| entries.get(index)).cloned() else { return };
        if item.submenu.is_some() {
            if item.enabled {
                self.open_submenu(level, index, cx);
            }
            return;
        }
        // `BegMenuItemUI.doClick`: a disabled item closes the menu too.
        let is_toggle = item.icon.state().is_some();
        if item.enabled {
            ActionListener::before(&item.id, Some(item.text.clone()), cx);
        }
        match &self.toggles {
            Some(toggles) if KeepPopup::of(&item.id, is_toggle).stays(clicked, cx) => {
                if item.enabled {
                    toggles.perform(item.id, Self::set_entries, cx);
                }
            }
            _ if item.enabled => cx.emit(PopupMenuEvent::Chosen(item.id)),
            _ => cx.emit(PopupMenuEvent::Dismissed),
        }
    }

    /// The enabled items of the deepest level, for the keyboard (`MenuSelectionManager`).
    fn navigable(&self, level: usize) -> Vec<usize> {
        self.level_entries(level)
            .map(|entries| {
                entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| matches!(entry, MenuEntry::Item(item) if item.enabled))
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A key pressed in the owner's window while the menu shows (`MenuKeyboardHelper`, which takes
    /// them without the focus). The menu keeps every key from the owner; the step is for a menu bar.
    pub(crate) fn key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> Option<BarStep> {
        if let Some(closes) = crate::menu_bar::modifier_alone(keystroke) {
            if closes {
                cx.emit(PopupMenuEvent::Dismissed);
            }
            return None;
        }
        crate::menu_bar::other_pressed();
        self.pending_submenu = None;
        // The deepest open level takes the keys (`BasicPopupMenuUI`'s actions on the last popup).
        let level = self.armed.len() - 1;
        let navigable = self.navigable(level);
        let current = self.armed[level];
        match keystroke.key.as_str() {
            "down" | "up" if !navigable.is_empty() => {
                let down = keystroke.key == "down";
                let position = current.and_then(|current| navigable.iter().position(|&i| i == current));
                let next = match (position, down) {
                    (None, true) => 0,
                    (None, false) => navigable.len() - 1,
                    (Some(p), true) => (p + 1) % navigable.len(),
                    (Some(p), false) => (p + navigable.len() - 1) % navigable.len(),
                };
                self.armed.truncate(level + 1);
                self.armed[level] = Some(navigable[next]);
                cx.notify();
            }
            "right" => {
                if let Some(index) = current
                    && let Some(MenuEntry::Item(MenuItem { submenu: Some(_), enabled: true, .. })) =
                        self.level_entries(level).and_then(|entries| entries.get(index))
                {
                    self.armed.truncate(level + 1);
                    let first = {
                        self.armed.push(None);
                        self.navigable(level + 1).first().copied()
                    };
                    self.armed[level + 1] = first;
                    cx.notify();
                } else {
                    return Some(BarStep::Next);
                }
            }
            "left" if level > 0 => {
                self.armed.truncate(level);
                cx.notify();
            }
            "left" => return Some(BarStep::Previous),
            "enter" | "space" => {
                if let Some(index) = current {
                    self.choose(level, index, None, cx);
                }
            }
            "escape" => {
                if level > 0 {
                    self.armed.truncate(level);
                    cx.notify();
                } else {
                    cx.emit(PopupMenuEvent::Dismissed);
                }
            }
            key if !keystroke.modifiers.control && !keystroke.modifiers.platform => {
                let mut letters = key.chars();
                if let (Some(letter), None) = (letters.next(), letters.next()) {
                    self.choose_letter(letter, cx);
                }
            }
            _ => {}
        }
        None
    }

    /// A letter typed (`BasicPopupMenuUI`'s `menuKeyTyped`): it chooses the enabled item it is the mnemonic of, or arms the
    /// next one of several.
    fn choose_letter(&mut self, letter: char, cx: &mut Context<Self>) {
        let level = self.armed.len() - 1;
        let letter = letter.to_lowercase().next();
        let entries = self.level_entries(level).unwrap_or_default();
        let is_match = |&index: &usize| match &entries[index] {
            MenuEntry::Item(item) => {
                let index = item.mnemonic_index(cx);
                index.is_some() && item.mnemonic.as_ref().and_then(Mnemonic::letter) == letter
            }
            _ => false,
        };
        let matching: Vec<usize> = self.navigable(level).into_iter().filter(is_match).collect();
        match matching.as_slice() {
            [] => {}
            [index] => self.choose(level, *index, None, cx),
            several => {
                let current = self.armed[level].and_then(|armed| several.iter().position(|&index| index == armed));
                self.armed[level] = Some(several[current.map_or(0, |current| (current + 1) % several.len())]);
                cx.notify();
            }
        }
    }

    /// One level's panel (`JBPopupMenu`): the items and separators in the popup's insets on its
    /// background.
    fn render_level(&self, level: usize, entries: &[MenuEntry], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = Colors::new(theme);
        // BegMenuItemUI.paint and IdeaMenuUI.paint call UISettings.setupAntialiasing
        // before laying out and painting the text, including the right-aligned shortcut.
        let painter = crate::fonts::painter_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let item_height = self.look.height(cx);
        let (gutter, width) = item_widths(entries, self.look, window, cx);
        let baseline = metrics.label_baseline(ITEM_INSET_Y as i32, (item_height - 2. * ITEM_INSET_Y) as i32);
        let armed = self.armed.get(level).copied().flatten();
        let item_inset = self.look.item_inset();
        let separator = self.look.separator();
        // `BasicGraphicsUtils.drawStringUnderlineCharAt` measures as the text is drawn.
        let ui_font = crate::fonts::ui_font(&theme.ui_font_family);
        let mut rows = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            match entry {
                MenuEntry::Separator => rows.push(
                    div()
                        .relative()
                        .h(px(separator.height))
                        .w(px(width))
                        .child(
                            div()
                                .absolute()
                                .left(px(separator.with_to_edge))
                                .top(px(separator.stripe_indent))
                                .w(px(width - 2. * separator.with_to_edge))
                                .h(px(1.))
                                .bg(colors.separator),
                        )
                        .into_any_element(),
                ),
                MenuEntry::Header(text) => {
                    rows.push(div().child(crate::list_popup::render_header(text.clone(), index == 0, width, cx)).into_any_element())
                }
                MenuEntry::Item(item) => {
                    let selected = armed == Some(index) && item.enabled && self.look != ItemLook::Aqua;
                    let foreground = if !item.enabled {
                        colors.disabled
                    } else if selected {
                        colors.selection_foreground
                    } else {
                        colors.foreground
                    };
                    // The checkmark has its own disabled variant; an action's icon is grayed
                    // (`ActionMenuItem`: `getDisabledIcon`).
                    let own_icon: Option<(AnyIcon, bool)> = match &item.icon {
                        MenuIcon::None | MenuIcon::Unchecked => None,
                        MenuIcon::Checked => Some((checkmark(theme, item.enabled, selected).into(), false)),
                        MenuIcon::Path(path) | MenuIcon::Toggle { path, .. } => Some((path.clone().into(), !item.enabled)),
                        MenuIcon::Badge(badge) => Some((badge.clone().into(), !item.enabled)),
                    };
                    let text_x = match self.look {
                        ItemLook::Action | ItemLook::MainMenu => item_inset + gutter + GAP,
                        look => item_inset + look.plain_text_x(&item.icon, entries, cx),
                    };
                    let text = |text: SharedString, x: f32, color: Hsla| {
                        div()
                            .absolute()
                            .left(px(x))
                            .top(metrics.top_for_baseline(baseline))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(color)
                            .child(text)
                    };
                    let mnemonic =
                        item.mnemonic_index(cx).and_then(|index| crate::mnemonic::underline(&item.text, index, &ui_font, size, window));
                    let mut row = div()
                        .id(("popup-menu-item", level * 1000 + index))
                        .relative()
                        .when(item.unported && crate::unported::enabled(), |row| row.child(crate::unported::overlay()))
                        .h(px(item_height))
                        .w(px(width))
                        .when(selected, |row| {
                            let selection = div().absolute().bg(colors.selection);
                            if self.look == ItemLook::Basic {
                                return row.child(selection.size_full());
                            }
                            // `IdeaMenuUI.paintRoundSelection`.
                            row.child(
                                selection
                                    .left(px(self.look.selection_inset()))
                                    .top(px(SELECTION_INSET_Y))
                                    .w(px(width - 2. * self.look.selection_inset()))
                                    .h(px(item_height - 2. * SELECTION_INSET_Y))
                                    .rounded(px(SELECTION_ARC / 2.)),
                            )
                        })
                        .when(matches!(item.icon, MenuIcon::Toggle { on: true, .. }), |row| {
                            let x =
                                item_inset + self.look.plain_rooms().map_or((GUTTER / 2.).floor() - ICON_SIZE / 2., |(before, _)| before);
                            row.child(toggle_frame(x, item_height, item.enabled, theme))
                        })
                        .children(own_icon.map(|(icon, disabled)| {
                            // As large as it is, centered in the gutter (`checkIconRect`).
                            let icon_size = icon.size(window, cx);
                            let icon_x = match self.look.plain_rooms() {
                                Some((before, _)) => before,
                                None => (GUTTER / 2.).floor() - (icon_size.width / 2.).floor(),
                            };
                            div()
                                .absolute()
                                .left(px(item_inset + icon_x))
                                .top(px(((item_height - icon_size.height) / 2.).floor()))
                                .child(icon.draw(disabled))
                        }))
                        // `secondaryIconRect`: a gap after the text; it looks the same in a disabled item.
                        .children(item.second_icon.clone().map(|second| {
                            let own = second.size(window, cx);
                            let text_width = f32::from(java_string_width(&item.text, &ui_font, size, window));
                            let top = (item_height / 2.).floor() - (own.height / 2.).floor();
                            div().absolute().left(px(text_x + text_width + GAP)).top(px(top)).child(second.draw_on_painter(false))
                        }))
                        .child(text(item.text.clone(), text_x, foreground))
                        .children(mnemonic.map(|(x, width)| {
                            let top = px(baseline as f32 + 1.);
                            div().absolute().left(px(text_x + x)).top(top).w(px(width)).h(px(1.)).bg(foreground)
                        }));
                    if item.submenu.is_some() {
                        // `IdeaMenuUI`: the arrow at the right, a pixel lower on macOS.
                        row = row.child(
                            div()
                                .absolute()
                                .left(px(width - item_inset - ICON_SIZE))
                                .top(px(((item_height - ICON_SIZE) / 2.).floor() + if cfg!(target_os = "macos") { 1. } else { 0. }))
                                .child(icon(ARROW).disabled(!item.enabled)),
                        );
                    } else if let Some(shortcut) = &item.shortcut {
                        let shortcut_color = if !item.enabled {
                            colors.disabled
                        } else if selected {
                            colors.accelerator_selection
                        } else {
                            colors.accelerator
                        };
                        let x = width - item_inset - f32::from(painter_string_width(shortcut, &painter, size, window));
                        row = row.child(text(shortcut.clone(), x, shortcut_color));
                    }
                    rows.push(row.into_any_element());
                }
            }
        }
        // The border, where the content draws it, takes the place of a pixel of the insets.
        let border = colors.content_border();
        let in_border = if border.is_some() { 1. } else { 0. };
        let (shift, max_shift) = (self.shift(level), self.max_shift(level, cx));
        let panel = div()
            .id(("popup-menu-panel", level))
            .size_full()
            .bg(colors.background)
            .when_some(border, |panel, color| panel.border_1().border_color(color))
            .py(px(POPUP_INSET_Y - in_border))
            .px(px(POPUP_INSET_X - in_border))
            .font(painter)
            .text_size(size);
        if max_shift == 0. {
            return panel.children(rows).into_any_element();
        }
        let fades = [(shift > 0., false), (shift < max_shift, true)].map(|(goes_on, below)| goes_on.then(|| fade(below, width, cx)));
        panel
            .overflow_hidden()
            .child(div().relative().top(px(-shift)).children(rows))
            .children(fades.into_iter().flatten())
            .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
                let turned = this.wheel.turn(&event.delta);
                this.scroll_level(level, turned as f32 * WHEEL_STEP, cx);
            }))
            .into_any_element()
    }
}

/// Where a menu goes on above or below its window (`JBPopupMenu.MyLayout.paintIfNeeded`): its edge fades out under an arrow.
/// `width` is that of the items.
fn fade(below: bool, width: f32, cx: &App) -> impl IntoElement {
    // `JBColor.background`.
    let color = cx.theme().color_or("List.background", 0x191A1C);
    let lines = (0..FADED_LINES).map(move |line| {
        let faded = div().absolute().left_0().w_full().h(px(1.)).bg(color.opacity(1. - line as f32 / FADED_LINES as f32));
        // The lowest one is past the window.
        if below { faded.bottom(px(line as f32 - 1.)) } else { faded.top(px(line as f32)) }
    });
    let arrow = icon(if below { "expui/general/chevronDown.svg" } else { "expui/general/chevronUp.svg" }).size(px(ICON_SIZE));
    let left = ((width + 2. * POPUP_INSET_X) / 2.).floor() - (ICON_SIZE / 2.).floor();
    let arrow = div().absolute().left(px(left)).child(arrow);
    div().absolute().inset_0().children(lines).child(if below { arrow.bottom_0() } else { arrow.top_0() })
}

/// A level's panel in its window (`HeavyWeightWindow`).
struct MenuLevel {
    menu: gpui::WeakEntity<PopupMenu>,
    level: usize,
}

impl Render for MenuLevel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let level = self.level;
        let menu = self.menu.upgrade();
        let on_mouse_move = menu.as_ref().and_then(|menu| menu.read(cx).on_mouse_move.clone());
        let mouse = menu.as_ref().map(|menu| mouse::own_mouse(menu.downgrade()));
        let panel = menu.and_then(|menu| {
            menu.update(cx, |menu, cx| {
                let entries = menu.level_entries(level)?.to_vec();
                Some(menu.render_level(level, &entries, window, cx))
            })
        });
        div().size_full().children(on_mouse_move.map(crate::popup_window::mouse_listener)).children(mouse).children(panel)
    }
}

/// Where a level's window is, on the screen, and which submenu it shows.
#[derive(Clone, PartialEq)]
struct LevelPlace {
    path: Vec<Option<usize>>,
    bounds: gpui::Bounds<Pixels>,
}

/// A level's window; none while it opens.
struct LevelWindow {
    place: LevelPlace,
    handle: Option<gpui::WindowHandle<MenuLevel>>,
}

impl LevelWindow {
    fn close(self, cx: &mut App) {
        if let Some(handle) = self.handle {
            cx.defer(move |cx| _ = handle.update(cx, |_, window, _| window.remove_window()));
        }
    }
}

impl PopupMenu {
    /// Where the open levels show, on the screen of the owner's `window`.
    fn places(&self, window: &Window, cx: &App) -> Vec<LevelPlace> {
        let origin = window.bounds().origin.map(f32::from);
        // `adjustPopupLocationToFitScreen`: the invoker's screen less its insets.
        let screen = crate::popup_window::allowed_bounds(window, cx).unwrap_or(window.bounds()).map(f32::from);
        let mut places = Vec::new();
        let item_height = self.look.height(cx);
        // Where the next level opens: the armed item's bounds.
        let mut invoker: Option<gpui::Bounds<f32>> = None;
        for level in 0..self.armed.len() {
            let Some(entries) = self.level_entries(level).filter(|entries| !entries.is_empty()) else { break };
            let mut size = level_size(entries, self.look, window, cx);
            // `getMaxHeight`.
            let max_height = match self.bar_item.filter(|_| level == 0).map(|item| item.map(f32::from)) {
                Some(item) => {
                    let above = item.origin.y + origin.y - screen.origin.y;
                    above.max(screen.size.height - above - item.size.height)
                }
                None => screen.size.height,
            };
            size.height = size.height.min(max_height);
            let at = match (invoker, self.bar_item) {
                (Some(item), _) => submenu_origin(item, size, screen, self.look),
                (None, Some(item)) => {
                    let item = item.map(f32::from);
                    bar_menu_origin(gpui::Bounds { origin: item.origin + origin, ..item }, size, screen)
                }
                (None, None) => {
                    popup_origin(point(origin.x + f32::from(self.position.x), origin.y + f32::from(self.position.y)), size, screen)
                }
            };
            places.push(LevelPlace { path: self.armed[..level].to_vec(), bounds: gpui::Bounds::new(at.map(px), size.map(px)) });
            invoker = self.armed[level].map(|index| gpui::Bounds {
                origin: point(
                    at.x + POPUP_INSET_X,
                    at.y + POPUP_INSET_Y + rows_height(&entries[..index], self.look, cx) - self.shift(level),
                ),
                size: gpui::size(size.width - 2. * POPUP_INSET_X, item_height),
            });
        }
        places
    }

    /// Closes the windows of the submenus that the menu moved on from, in the same step. They have nothing to show any more, and would
    /// be drawn empty before the next `update_windows`: on Windows as a white line, the edge of a hidden title bar.
    fn close_left_levels(&mut self, cx: &mut Context<Self>) {
        let is_open = |(level, shown): &(usize, &LevelWindow)| self.armed.len() > *level && shown.place.path == self.armed[..*level];
        let keep = self.windows.iter().enumerate().take_while(is_open).count();
        self.close_levels(keep, cx);
    }

    /// Closes the windows of the levels from `keep` on.
    fn close_levels(&mut self, keep: usize, cx: &mut App) {
        for closed in self.windows.drain(keep..) {
            closed.close(cx);
        }
        self.shifts.truncate(keep);
        self.edge_scroll.take_if(|scroll| scroll.level >= keep);
    }

    /// Opens the windows of the levels that show, and closes the others'.
    fn update_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_closed || self.waits_for_release(window) {
            return;
        }
        self.hover_rest.get_or_insert_with(|| crate::hover_rest::HoverRest::everywhere(self.spared, cx));
        let places = self.places(window, cx);
        let keep = self.windows.iter().zip(&places).take_while(|(shown, place)| shown.place == **place).count();
        self.close_levels(keep, cx);
        let display_id = window.display(cx).map(|display| display.id());
        for (level, place) in places.into_iter().enumerate().skip(keep) {
            let options = gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(place.bounds)),
                titlebar: None,
                focus: false,
                kind: crate::popup_window::kind(window),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                display_id,
                ..Default::default()
            };
            self.windows.push(LevelWindow { place: place.clone(), handle: None });
            let menu = cx.weak_entity();
            let entity = cx.entity();
            let task = cx.open_window(options, move |window, cx| {
                let border = Colors::new(cx.theme()).border;
                // `IdeaPopupMenuUI.installDefaults`: the runtime draws a dark theme's border.
                crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
                // `PopupFactory`'s windows can't take the focus (`setFocusableWindowState(false)`).
                crate::drag_image::make_unfocusable(window);
                cx.new(|cx| {
                    cx.observe(&entity, |_, _, cx| cx.notify()).detach();
                    MenuLevel { menu, level }
                })
            });
            cx.spawn(async move |menu, cx| {
                let Ok(handle) = task.await else { return };
                let kept = menu.update(cx, |menu, _| match menu.windows.get_mut(level) {
                    Some(shown) if shown.place == place && shown.handle.is_none() => {
                        shown.handle = Some(handle);
                        true
                    }
                    _ => false,
                });
                // The menu moved on or closed while the window opened.
                if !kept.unwrap_or(false) {
                    handle.update(cx, |_, window, _| window.remove_window()).ok();
                }
            })
            .detach();
        }
    }
}

/// The menu in its owner's window, which keeps the focus. What shows is in windows of its own, as a
/// `JBPopupMenu` is never lightweight (`setLightWeightPopupEnabled(false)`).
impl Render for PopupMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Not `defer_in`, which may take the window of a level, where the menu is drawn too.
        let menu = cx.entity();
        window.defer(cx, move |window, cx| menu.update(cx, |menu, cx| menu.update_windows(window, cx)));
        gpui::Empty
    }
}

/// A gutter's width, where the menu has one (`IdeaPopupMenuUI.hideEmptyIcon`: it shows when an item
/// of the menu has an icon), and the items' width.
fn item_widths(entries: &[MenuEntry], look: ItemLook, window: &Window, cx: &App) -> (f32, f32) {
    let theme = cx.theme();
    // BegMenuItemUI.getPreferredSize measures with the component's integer metrics.
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let text_width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
    let has_icon = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.icon != MenuIcon::None);
    let gutter = if look == ItemLook::MainMenu || entries.iter().any(has_icon) { GUTTER } else { 0. };
    let second_width = |item: &MenuItem| item.second_icon.as_ref().map_or(0., |icon| icon.size(window, cx).width);
    let width = entries
        .iter()
        .filter_map(|entry| match entry {
            MenuEntry::Item(item) => Some(match look {
                // `IdeaMenuUI.getPreferredMenuItemSize` asks the toolkit for the metrics.
                ItemLook::Action | ItemLook::MainMenu if item.submenu.is_some() => {
                    item_width(item, gutter, second_width(item), look, &|text: &str| {
                        f32::from(crate::text_metrics::integer_string_width(text, &font, theme.ui_font_size, window))
                    })
                }
                ItemLook::Action | ItemLook::MainMenu => item_width(item, gutter, second_width(item), look, &text_width),
                ItemLook::Aqua | ItemLook::Basic => {
                    let after = look.plain_rooms().map_or(0., |(_, after)| after);
                    look.preferred(2. * look.item_inset() + look.plain_text_x(&item.icon, entries, cx) + text_width(&item.text) + after)
                }
            }),
            MenuEntry::Header(text) => Some(crate::list_popup::header_width(text, window, cx)),
            MenuEntry::Separator => None,
        })
        .fold(0., f32::max);
    (gutter, width)
}

/// A level's window's size.
fn level_size(entries: &[MenuEntry], look: ItemLook, window: &Window, cx: &App) -> gpui::Size<f32> {
    let (_, width) = item_widths(entries, look, window, cx);
    gpui::size(width + 2. * POPUP_INSET_X, level_height(entries, look, cx))
}

fn level_height(entries: &[MenuEntry], look: ItemLook, cx: &App) -> f32 {
    rows_height(entries, look, cx) + 2. * POPUP_INSET_Y
}

/// The height of a run of entries.
fn rows_height(entries: &[MenuEntry], look: ItemLook, cx: &App) -> f32 {
    entries.iter().enumerate().map(|(index, entry)| entry_height(index, entry, look, cx)).sum()
}

fn entry_height(index: usize, entry: &MenuEntry, look: ItemLook, cx: &App) -> f32 {
    match entry {
        MenuEntry::Item(_) => look.height(cx),
        MenuEntry::Separator => look.separator().height,
        MenuEntry::Header(_) => crate::list_popup::header_height(index == 0, cx),
    }
}

/// A menu shown at a point (`JPopupMenu.show`): moved inside the screen
/// (`adjustPopupLocationToFitScreen`), then up by its top inset and a pixel (`fixPopupLocation`).
fn popup_origin(at: Point<f32>, size: gpui::Size<f32>, screen: gpui::Bounds<f32>) -> Point<f32> {
    let fitted = fit_screen(at, size, screen);
    point(fitted.x, fitted.y - POPUP_INSET_Y - 1.)
}

/// A submenu (`JMenu.getPopupMenuOrigin`): right of its item, or left when it does not fit there and
/// the left has more room; down from the item's top, or up from its bottom likewise. Then moved
/// inside the screen and, in a popup menu, up by half the top inset (`fixPopupLocation`), a pixel less on macOS.
fn submenu_origin(item: gpui::Bounds<f32>, size: gpui::Size<f32>, screen: gpui::Bounds<f32>, look: ItemLook) -> Point<f32> {
    let (x_offset, y_offset) = SUBMENU_OFFSET;
    let mut x = item.size.width + x_offset;
    let from = item.origin - screen.origin;
    if from.x + x + size.width >= screen.size.width && screen.size.width - item.size.width < 2. * from.x {
        x = -x_offset - size.width;
    }
    let mut y = y_offset;
    if from.y + y + size.height >= screen.size.height && screen.size.height - item.size.height < 2. * from.y {
        y = item.size.height - y_offset - size.height;
    }
    let fitted = fit_screen(point(item.origin.x + x, item.origin.y + y), size, screen);
    if look == ItemLook::MainMenu {
        return fitted;
    }
    let mac = if cfg!(target_os = "macos") { 1. } else { 0. };
    point(fitted.x, fitted.y - (POPUP_INSET_Y / 2.).floor() + mac)
}

/// The menu of a menu bar's item (`JMenu.getPopupMenuOrigin`, `Menu.menuPopupOffsetX` and `Menu.menuPopupOffsetY` being 0):
/// under it from its left edge, or up to its right edge and over it where there is more room.
fn bar_menu_origin(item: gpui::Bounds<f32>, size: gpui::Size<f32>, screen: gpui::Bounds<f32>) -> Point<f32> {
    let from = item.origin - screen.origin;
    let more_left = screen.size.width - item.size.width < 2. * from.x;
    let x = if from.x + size.width >= screen.size.width && more_left { item.size.width - size.width } else { 0. };
    let more_above = screen.size.height - item.size.height < 2. * from.y;
    let below = from.y + item.size.height + size.height < screen.size.height || !more_above;
    let y = if below { item.size.height } else { -size.height };
    fit_screen(point(item.origin.x + x, item.origin.y + y), size, screen)
}

/// Which entry of a menu bar's menu is armed as it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArmAt {
    First,
    FirstEnabled,
    LastEnabled,
}

/// `JPopupMenu.adjustPopupLocationToFitScreen`.
fn fit_screen(at: Point<f32>, size: gpui::Size<f32>, screen: gpui::Bounds<f32>) -> Point<f32> {
    fit(at - screen.origin, size, screen.size) + screen.origin
}

/// The same in a window standing in for the screen, from its corner.
pub(crate) fn fit(at: Point<f32>, size: gpui::Size<f32>, bounds: gpui::Size<f32>) -> Point<f32> {
    let mut at = at;
    if at.x + size.width > bounds.width {
        at.x = bounds.width - size.width;
    }
    if at.y + size.height > bounds.height {
        at.y = bounds.height - size.height;
    }
    point(at.x.max(0.), at.y.max(0.))
}

/// Presents a menu's items (`ActionUpdater.expandActionGroup`): `update` sets an item's text, state,
/// icon and, for a group that computes them, its children, and returns whether it shows. A
/// submenu left with no items does not show (`hideIfNoVisibleChildren`); one that performs
/// itself (`isPerformGroup`) is turned into an item by `update` taking its submenu away.
pub fn present(entries: Vec<MenuEntry>, update: &impl Fn(&mut MenuItem) -> bool) -> Vec<MenuEntry> {
    entries
        .into_iter()
        .filter_map(|entry| match entry {
            MenuEntry::Separator | MenuEntry::Header(_) => Some(entry),
            MenuEntry::Item(mut item) => {
                if !update(&mut item) {
                    return None;
                }
                // An item enabled to run works; one left disabled without its owner deciding is
                // unported.
                if item.enabled {
                    item.unported = false;
                }
                if let Some(children) = item.submenu.take() {
                    let children = present(children, update);
                    // A submenu works while any of its items does.
                    if children.iter().any(|child| matches!(child, MenuEntry::Item(child) if !child.unported)) {
                        item.unported = false;
                    }
                    if !children.iter().any(|child| matches!(child, MenuEntry::Item(_))) {
                        return None;
                    }
                    item.submenu = Some(children);
                }
                Some(MenuEntry::Item(item))
            }
        })
        .collect()
}

/// `MenuItemPresentationFactory`: the entries without their actions' icons, unless menus show them. A toggle keeps
/// its check mark.
pub fn shown_icons(mut entries: Vec<MenuEntry>, cx: &App) -> Vec<MenuEntry> {
    fn hide(entries: &mut [MenuEntry]) {
        for entry in entries {
            let MenuEntry::Item(item) = entry else { continue };
            match item.icon {
                MenuIcon::Path(_) => item.icon = MenuIcon::None,
                MenuIcon::Toggle { on, .. } => item.icon = MenuIcon::toggle(on),
                _ => {}
            }
            hide(item.submenu.as_deref_mut().unwrap_or_default());
        }
    }
    if !UiSettings::get(cx).icons_in_menus {
        hide(&mut entries);
    }
    entries
}

/// A view's popup while it shows: a popup menu (`ActionPopupMenu`) or a list popup
/// (`ListPopupImpl`), and the focus it gives back when it closes.
#[derive(Default)]
pub struct ContextMenu {
    open: Option<OpenPopup>,
    /// One that shows once what it goes by is read.
    filling: Option<filling::Filling>,
    /// The button whose popup closed last, and when.
    closed: Option<(SharedString, std::time::Instant)>,
}

/// `ide.popup.hide.show.threshold`.
pub const RECENTLY: std::time::Duration = std::time::Duration::from_millis(200);

type PopupCallback = std::rc::Rc<dyn Fn(&mut App)>;

/// The popup that can stay open for its toggles.
enum Toggling {
    Menu(gpui::WeakEntity<PopupMenu>),
    List(gpui::WeakEntity<crate::list_popup::ListPopup>),
    None,
}

struct OpenPopup {
    window: gpui::AnyWindowHandle,
    /// The menu, for one, which the window's mouse closes and chooses in.
    menu: Option<gpui::Entity<PopupMenu>>,
    dismiss: PopupCallback,
    previous: Option<FocusHandle>,
    /// See [`ContextMenu::set_button`].
    button: Option<SharedString>,
    /// Runs once it has closed, before what was chosen.
    closed: Option<PopupCallback>,
    toggling: Toggling,
    /// Performs an item without closing the popup.
    perform: std::rc::Rc<dyn Fn(SharedString, &mut App)>,
    _subscription: gpui::Subscription,
    /// A menu's keys and closing as its owner is left.
    _menu: Option<[gpui::Subscription; 2]>,
}

impl ContextMenu {
    // An editor area can render into multiple windows. subscribe_in follows
    // the last window that rendered the owner, which can change while a menu
    // is open. Restore focus and dispatch in the window that opened it.
    fn subscribe<V: 'static, P: gpui::EventEmitter<E> + 'static, E: 'static>(
        popup: &gpui::Entity<P>,
        window: &Window,
        cx: &mut Context<V>,
        callback: impl Fn(&mut V, &E, &mut Window, &mut Context<V>) + 'static,
    ) -> gpui::Subscription {
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        App::subscribe(cx, popup, move |_, event, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = owner.update(cx, |view, cx| callback(view, event, window, cx));
            });
        })
    }

    /// `on_choose` for an item of a popup that stays open.
    fn performer<V: 'static>(
        on_choose: &std::rc::Rc<impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static>,
        window: &Window,
        cx: &Context<V>,
    ) -> std::rc::Rc<dyn Fn(SharedString, &mut App)> {
        let (on_choose, owner, handle) = (on_choose.clone(), cx.weak_entity(), window.window_handle());
        std::rc::Rc::new(move |id, cx| {
            handle.update(cx, |_, window, cx| owner.update(cx, |view, cx| on_choose(view, id, window, cx)).ok()).ok();
        })
    }

    /// What gives the popup that shows its entries anew, for the view's window.
    fn toggles<V: 'static, E: 'static>(
        perform: std::rc::Rc<dyn Fn(SharedString, &mut App)>,
        entries: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Vec<E> + 'static,
        window: &Window,
        cx: &Context<V>,
    ) -> Toggles<E> {
        let (owner, handle) = (cx.weak_entity(), window.window_handle());
        let entries = move |cx: &mut App| {
            handle.update(cx, |_, window, cx| owner.update(cx, |view, cx| entries(view, window, cx)).ok()).ok().flatten()
        };
        Toggles::new(move |id, cx| perform(id, cx), entries)
    }

    /// The menu just shown stays open for its toggles as the option says (`KeepPopupOnPerform`), and shows `entries`
    /// after each.
    pub fn keep_for_toggles<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        entries: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Vec<MenuEntry> + 'static,
        window: &Window,
        cx: &mut Context<V>,
    ) {
        let Some(OpenPopup { toggling: Toggling::Menu(popup), perform, .. }) = &menu(view).open else { return };
        let (popup, toggles) = (popup.clone(), Self::toggles(perform.clone(), entries, window, cx));
        popup.update(cx, |popup, _| popup.toggles = Some(toggles)).ok();
    }

    /// [`Self::keep_for_toggles`] for a menu whose owner isn't the view that shows it.
    pub fn set_toggles(&self, toggles: Toggles<MenuEntry>, cx: &mut App) {
        if let Some(OpenPopup { toggling: Toggling::Menu(popup), .. }) = &self.open {
            popup.update(cx, |popup, _| popup.toggles = Some(toggles)).ok();
        }
    }

    /// `on_mouse_move` hears of each move of the mouse over the menu just shown, with its place on the screen.
    pub(crate) fn follow_mouse(&self, on_mouse_move: impl Fn(Point<Pixels>, &mut App) + 'static, cx: &mut App) {
        if let Some(OpenPopup { toggling: Toggling::Menu(popup), .. }) = &self.open {
            popup.update(cx, |popup, _| popup.on_mouse_move = Some(std::rc::Rc::new(on_mouse_move))).ok();
        }
    }

    /// [`Self::keep_for_toggles`] for a list popup.
    pub fn keep_list_for_toggles<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        entries: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Vec<crate::list_popup::ListEntry> + 'static,
        window: &Window,
        cx: &mut Context<V>,
    ) {
        let Some(OpenPopup { toggling: Toggling::List(popup), perform, .. }) = &menu(view).open else { return };
        let (popup, toggles) = (popup.clone(), Self::toggles(perform.clone(), entries, window, cx));
        popup.update(cx, |popup, _| popup.set_toggles(toggles)).ok();
    }

    /// Shows `entries` at a window position for the view `V` that keeps this menu (reached through
    /// `menu`). When an item is chosen, the focus goes back where it was and `on_choose` runs with
    /// the item's action id.
    pub fn show<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        entries: Vec<MenuEntry>,
        position: Point<Pixels>,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        Self::show_with_look(view, menu, entries, ItemLook::Action, position, on_choose, window, cx);
    }

    /// [`Self::show`] with items of another look.
    #[allow(clippy::too_many_arguments)]
    pub fn show_with_look<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        entries: Vec<MenuEntry>,
        look: ItemLook,
        position: Point<Pixels>,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if entries.is_empty() {
            return;
        }
        let from = window.bounds().origin + position;
        let popup = cx.new(|cx| {
            let mut popup = PopupMenu { look, ..PopupMenu::new(entries, position, cx) };
            popup.begin_drag_session(from, cx);
            popup.wait_for_release();
            popup
        });
        let on_choose = std::rc::Rc::new(on_choose);
        let perform = Self::performer(&on_choose, window, cx);
        let subscription = Self::subscribe(&popup, window, cx, move |view, event, window, cx| {
            let chosen = match event {
                PopupMenuEvent::Chosen(id) => Some(id.clone()),
                PopupMenuEvent::Dismissed => None,
            };
            Self::closed(view, menu, chosen, on_choose.as_ref(), window, cx);
        });
        let dismiss = popup.clone();
        let open = OpenPopup {
            window: window.window_handle(),
            menu: Some(popup.clone()),
            _menu: None,
            dismiss: std::rc::Rc::new(move |cx| dismiss.update(cx, |_, cx| cx.emit(PopupMenuEvent::Dismissed))),
            previous: None,
            button: None,
            closed: None,
            toggling: Toggling::Menu(popup.downgrade()),
            perform,
            _subscription: subscription,
        };
        menu(view).set_open(open, cx);
        let keys = popup.downgrade();
        let owner = window.window_handle();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == owner {
                cx.stop_propagation();
                keys.update(cx, |menu, cx| menu.key(&event.keystroke, cx)).ok();
            }
        });
        // Leaving the window closes the menu (`UngrabEvent`).
        let left = popup.downgrade();
        let subscription = cx.observe_window_activation(window, move |_, window, cx| {
            if !window.is_window_active() {
                left.update(cx, |_, cx| cx.emit(PopupMenuEvent::Dismissed)).ok();
            }
        });
        menu(view).open.as_mut().expect("just opened")._menu = Some([keys, subscription]);
        cx.notify();
    }

    /// Shows a list popup (`JBPopupFactory.createActionGroupPopup`) for the view `V`, as [`Self::show`]
    /// shows a menu.
    #[allow(clippy::too_many_arguments)]
    pub fn show_list<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        title: Option<SharedString>,
        entries: Vec<crate::list_popup::ListEntry>,
        position: Point<Pixels>,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        Self::show_list_with(view, menu, title, entries, position, crate::list_popup::ListStyle::actions(), on_choose, window, cx);
    }

    /// Shows a list popup without a title, in a style of its own.
    #[allow(clippy::too_many_arguments)]
    pub fn show_list_styled<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        entries: Vec<crate::list_popup::ListEntry>,
        position: Point<Pixels>,
        style: crate::list_popup::ListStyle,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        Self::show_list_with(view, menu, None, entries, position, style, on_choose, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_list_with<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        title: Option<SharedString>,
        entries: Vec<crate::list_popup::ListEntry>,
        position: Point<Pixels>,
        style: crate::list_popup::ListStyle,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let popup = cx.new(|cx| {
            let list = crate::list_popup::ListPopup::new(title, entries, cx).with_style(style);
            if let Some(hint) = style.search_hint { list.searchable(hint, cx) } else { list }
        });
        let mut position = position;
        if style.rises {
            position = crate::popup_window::over(position, popup.read(cx).size_for_window(window, cx), cx);
        }
        Self::show_popup(view, menu, popup, position, style.above, on_choose, window, cx);
    }

    /// Shows a list popup made elsewhere, with its bottom at `above` where it doesn't fit below
    /// `position`.
    #[allow(clippy::too_many_arguments)]
    pub fn show_popup<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        popup: gpui::Entity<crate::list_popup::ListPopup>,
        position: Point<Pixels>,
        above: Option<f32>,
        on_choose: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        use crate::list_popup::ListPopupEvent;
        let on_choose = std::rc::Rc::new(on_choose);
        let perform = Self::performer(&on_choose, window, cx);
        let subscription = Self::subscribe(&popup, window, cx, move |view, event, window, cx| {
            let chosen = match event {
                ListPopupEvent::Chosen(id) => Some(id.clone()),
                ListPopupEvent::Dismissed => None,
                // Its window shows them.
                ListPopupEvent::Step(_) | ListPopupEvent::More(_) | ListPopupEvent::Hovered => return,
            };
            Self::closed(view, menu, chosen, on_choose.as_ref(), window, cx);
        });
        let dismiss = popup.clone();
        let open = OpenPopup {
            window: window.window_handle(),
            menu: None,
            _menu: None,
            dismiss: std::rc::Rc::new(move |cx| dismiss.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed))),
            previous: window.focused(cx),
            button: None,
            closed: None,
            toggling: Toggling::List(popup.downgrade()),
            perform,
            _subscription: subscription,
        };
        menu(view).set_open(open, cx);
        // `PopupWindow` fits it on the screen.
        let frame = window.bounds().origin;
        let mut origin = frame + position;
        if let Some(line_top) = above {
            let (list, screen) = (popup.read(cx), crate::popup_window::allowed_bounds(window, cx));
            let (size, title) = (list.size_for_window(window, cx), list.title_height(cx));
            origin = crate::popup_window::best_place(origin, frame.y + px(line_top), size, title, screen, cx);
        }
        // Left without a choice, it closes as Escape closes it.
        let left = popup.downgrade();
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            if chosen.is_none() {
                left.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed)).ok();
            }
        };
        crate::list_popup::PopupWindow::open_popup(popup, origin, window, on_close, cx);
        cx.notify();
    }

    /// Shows a popup asking for a name (`NewItemPopupUtil.createNewItemPopup`), centered in the
    /// window; `on_apply` runs with the name its validator accepts.
    pub fn show_input<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        popup: gpui::Entity<crate::input_popup::InputPopup>,
        on_apply: impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        use crate::input_popup::InputPopupEvent;
        let subscription = Self::subscribe(&popup, window, cx, move |view, event, window, cx| {
            let applied = match event {
                InputPopupEvent::Applied(name) => Some(SharedString::from(name.clone())),
                InputPopupEvent::Dismissed => None,
            };
            Self::closed(view, menu, applied, &on_apply, window, cx);
        });
        let dismiss = popup.clone();
        let open = OpenPopup {
            window: window.window_handle(),
            menu: None,
            _menu: None,
            dismiss: std::rc::Rc::new(move |cx| dismiss.update(cx, |_, cx| cx.emit(InputPopupEvent::Dismissed))),
            previous: None,
            button: None,
            closed: None,
            toggling: Toggling::None,
            perform: std::rc::Rc::new(|_, _| {}),
            _subscription: subscription,
        };
        menu(view).set_open(open, cx);
        crate::input_popup::show(popup, window, cx);
        cx.notify();
    }

    /// One that is still open closes without a choice.
    fn set_open(&mut self, open: OpenPopup, cx: &mut App) {
        self.filling = None;
        if let Some(before) = self.open.replace(open) {
            cx.defer(move |cx| {
                (before.dismiss)(cx);
                if let Some(menu) = before.menu {
                    menu.update(cx, |menu, cx| menu.close_windows(cx));
                }
                if let Some(closed) = before.closed {
                    closed(cx);
                }
            });
        }
    }

    fn closed<V: 'static>(
        view: &mut V,
        menu: fn(&mut V) -> &mut ContextMenu,
        chosen: Option<SharedString>,
        on_choose: &impl Fn(&mut V, SharedString, &mut Window, &mut Context<V>),
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let Some(open) = menu(view).open.take() else { return };
        menu(view).closed = open.button.map(|button| (button, std::time::Instant::now()));
        if let Some(menu) = open.menu {
            menu.update(cx, |menu, cx| menu.close_windows(cx));
        }
        if let Some(previous) = open.previous {
            window.focus(&previous, cx);
        }
        if let Some(closed) = open.closed {
            cx.defer(move |cx| closed(cx));
        }
        if let Some(id) = chosen {
            on_choose(view, id, window, cx);
        }
        cx.notify();
    }

    /// Runs `closed` when the open popup closes, whether something is chosen or not.
    pub fn on_close(&mut self, closed: impl Fn(&mut App) + 'static) {
        if let Some(open) = &mut self.open {
            open.closed = Some(std::rc::Rc::new(closed));
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The popup just shown is that of the button with this ID, for [`Self::is_recently_closed`].
    pub fn set_button(&mut self, button: impl Into<SharedString>) {
        if let Some(open) = &mut self.open {
            open.button = Some(button.into());
        }
    }

    /// Whether the button's popup just closed, as by the press of the same click, which then doesn't open it again
    /// (`PopupState.isRecentlyHidden`).
    pub fn is_recently_closed(&self, button: &str) -> bool {
        self.closed.as_ref().is_some_and(|(closed, at)| closed == button && at.elapsed() < RECENTLY)
    }

    /// Closes the popup without a choice (`JBPopup.cancel`), as when what it belongs to goes.
    pub fn close(&self, cx: &mut App) {
        if let Some(dismiss) = self.open.as_ref().map(|open| open.dismiss.clone()) {
            cx.defer(move |cx| dismiss(cx));
        }
    }

    /// What an open menu needs in the window that it belongs to. The menu itself is in windows of its own.
    pub fn render(&self, window: &Window) -> Option<AnyElement> {
        let filling = self.filling.as_ref().and_then(|filling| filling.render(window));
        let open = self.render_open(window);
        (filling.is_some() || open.is_some()).then(|| div().absolute().size_0().children(filling).children(open).into_any_element())
    }

    fn render_open(&self, window: &Window) -> Option<AnyElement> {
        let open = self.open.as_ref().filter(|open| open.window == window.window_handle())?;
        let menu = open.menu.clone()?;
        let dismiss = open.dismiss.clone();
        let mouse = owner_mouse(Some(menu.downgrade()), |_| false, move |cx| dismiss(cx));
        Some(div().absolute().size_0().child(menu).child(mouse).into_any_element())
    }
}

/// The item's preferred width (`BegMenuItemUI.getPreferredSize`): the text, the shortcut and 7
/// gaps, the second icon `second` wide and 2 gaps, the gutter, 4 gaps and the insets; `IdeaMenuUI` puts the arrow where the shortcut is.
/// Odd widths only.
fn item_width(item: &MenuItem, gutter: f32, second: f32, look: ItemLook, text_width: &impl Fn(&str) -> f32) -> f32 {
    let mut width = text_width(&item.text);
    if item.submenu.is_some() {
        width += ICON_SIZE;
    } else if let Some(shortcut) = &item.shortcut {
        width += text_width(shortcut) + 7. * GAP;
    }
    if item.second_icon.is_some() {
        width += second + 2. * GAP;
    }
    width += gutter + 2. * GAP + 2. * GAP + 2. * look.item_inset();
    if width % 2. == 0. { width + 1. } else { width }
}

/// `LafIconLookup.getIcon("checkmark")`, selected and disabled variants; a light theme with a light
/// selection keeps the regular one on it (`isUseRegularIconOnSelection`).
pub(crate) fn checkmark(theme: &crate::Theme, enabled: bool, selected: bool) -> &'static str {
    let background = theme.color_or("PopupMenu.selectionBackground", 0x2E436E);
    match (theme.is_dark(), enabled, selected && (theme.is_dark() || crate::color_util::is_dark(background))) {
        (true, false, _) => "darcula/checkmarkDisabled.svg",
        (true, true, true) => "darcula/checkmarkSelected.svg",
        (true, true, false) => "darcula/checkmark.svg",
        (false, false, _) => "intellij/checkmarkDisabled.svg",
        (false, true, true) => "intellij/checkmarkSelected.svg",
        (false, true, false) => "intellij/checkmark.svg",
    }
}

/// Separators only between items (`ActionUpdater.removeUnnecessarySeparators`: of several the last stays, and at the top one
/// with a caption), down the submenus too. Whether disabled submenus stay without items (`Presentation.isDisableGroupIfEmpty`)
/// is for whoever makes the entries to say.
fn tidy(entries: Vec<MenuEntry>, keeps_empty: bool) -> Vec<MenuEntry> {
    let entries = entries.into_iter().filter_map(|entry| {
        let MenuEntry::Item(mut item) = entry else { return Some(entry) };
        item.submenu = item.submenu.map(|children| tidy(children, keeps_empty));
        // A group that would compute its children, left without any (`hideIfNoVisibleChildren`).
        let hides = !keeps_empty && item.submenu.as_ref().is_some_and(Vec::is_empty);
        (!hides).then_some(MenuEntry::Item(item))
    });
    tidy_separators(entries)
}

/// The separators of one menu, as [`tidy`] has them.
pub fn tidy_separators(entries: impl IntoIterator<Item = MenuEntry>) -> Vec<MenuEntry> {
    let is_separator = |entry: &mut MenuEntry| !matches!(entry, MenuEntry::Item(_));
    let mut out: Vec<MenuEntry> = Vec::new();
    for mut entry in entries {
        if is_separator(&mut entry) {
            out.pop_if(is_separator);
            if out.is_empty() && entry == MenuEntry::Separator {
                continue;
            }
        }
        out.push(entry);
    }
    out.pop_if(is_separator);
    out
}

/// The menu's colors (`IdeaPopupMenuUI`, `BegMenuItemUI` and the theme's `MenuItem` keys).
struct Colors {
    background: Hsla,
    border: Hsla,
    menu_border: Hsla,
    foreground: Hsla,
    disabled: Hsla,
    selection: Hsla,
    selection_foreground: Hsla,
    accelerator: Hsla,
    accelerator_selection: Hsla,
    separator: Hsla,
}

impl Colors {
    /// A menu's border where its content draws it, not the runtime on its window.
    fn content_border(&self) -> Option<Hsla> {
        if cfg!(target_os = "macos") {
            None
        } else if cfg!(target_os = "windows") {
            Some(self.border)
        } else {
            Some(self.menu_border)
        }
    }

    fn new(theme: &crate::Theme) -> Self {
        Self {
            background: theme.color_chain(&["PopupMenu.background", "Menu.background"], 0x26282C),
            border: theme.color_or("Popup.borderColor", 0x33353B),
            menu_border: theme.color_or("Menu.borderColor", if theme.is_dark() { 0x515151 } else { 0xCDCDCD }),
            foreground: theme.color_or("MenuItem.foreground", 0xD1D3D9),
            disabled: theme.color_or("MenuItem.disabledForeground", 0x4C4F56),
            selection: theme.color_or("Menu.selectionBackground", 0x2A4371),
            selection_foreground: theme.color_or("MenuItem.selectionForeground", 0xD1D3D9),
            accelerator: theme.color_or("MenuItem.acceleratorForeground", 0x73767C),
            accelerator_selection: theme.color_or("MenuItem.acceleratorSelectionForeground", 0x73767C),
            separator: theme.color_or("Menu.separatorColor", 0x33353B),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_follow_beg_menu_item_ui() {
        // IntelliJ's gutter popup: "Add Mnemonic Bookmark…" (170) with "⌥F3" (29) is 287 wide.
        let widths = |text: &str| match text {
            "Add Mnemonic Bookmark…" => 170.,
            "⌥F3" => 29.,
            "Highlight Only Current Declaration" => 214.,
            _ => 0.,
        };
        let mut item = MenuItem::new("ToggleBookmarkWithMnemonic", "Add Mnemonic Bookmark…");
        item.shortcut = Some("⌥F3".into());
        assert_eq!(item_width(&item, GUTTER, 0., ItemLook::Action, &widths), 287.);
        assert_eq!(item_width(&MenuItem::new("x", "Highlight Only Current Declaration"), GUTTER, 0., ItemLook::Action, &widths), 275.);
    }

    #[gpui::test]
    fn plain_items_follow_the_system(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let item = |icon: MenuIcon| MenuEntry::Item(MenuItem { icon, ..MenuItem::new("x", "x") });
        let icon = MenuIcon::Path("expui/general/search.svg".into());
        let entries = [item(MenuIcon::None), item(icon.clone())];
        // IntelliJ's text is 16 in from the insets on macOS, and after an icon of its own 36; elsewhere all are 24 in with an icon.
        cx.update(|cx| {
            let icons = [&MenuIcon::None, &icon];
            assert_eq!(icons.map(|icon| ItemLook::Aqua.plain_text_x(icon, &entries, cx)), [16., 36.]);
            assert_eq!(icons.map(|icon| ItemLook::Basic.plain_text_x(icon, &entries, cx)), [24., 24.]);
            assert_eq!(ItemLook::Basic.plain_text_x(&MenuIcon::None, &entries[..1], cx), 4.);
        });
        // "Plugins" (44) beside an icon: 107 wide elsewhere, where the sizes are odd.
        assert_eq!(ItemLook::Basic.preferred(2. * 13. + 24. + 44. + 12.), 107.);
        assert_eq!((ItemLook::Basic.preferred(19.), ItemLook::Aqua.preferred(18.)), (19., 18.));
    }

    #[test]
    fn placed_as_intellij_places_them() {
        let screen = gpui::Bounds { origin: point(0., 0.), size: gpui::size(1728., 1117.) };
        // Shown at a click at (640, 387): IntelliJ's popup shows at (640, 380).
        assert_eq!(popup_origin(point(640., 387.), gpui::size(289., 247.), screen), point(640., 380.));
        // Near the bottom it moves up into the screen, then up by 7.
        assert_eq!(popup_origin(point(640., 1000.), gpui::size(289., 247.), screen), point(640., 1117. - 247. - 7.));
        // The Appearance submenu of that popup (item 1,189 287x26): IntelliJ's at (928, 563) on macOS.
        let item = gpui::Bounds { origin: point(641., 380. + 189.), size: gpui::size(287., 26.) };
        if cfg!(target_os = "macos") {
            assert_eq!(submenu_origin(item, gpui::size(261., 142.), screen, ItemLook::Action), point(928., 563.));
        }
        // Without room at the right it opens to the left.
        let item = gpui::Bounds { origin: point(1400., 300.), size: gpui::size(287., 26.) };
        assert_eq!(submenu_origin(item, gpui::size(261., 142.), screen, ItemLook::Action).x, 1400. - SUBMENU_OFFSET.0 - 261.);
    }

    #[test]
    fn separators_only_between_items() {
        let entries = vec![
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("a", "A")),
            MenuEntry::Separator,
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("b", "B")),
            MenuEntry::Separator,
        ];
        let tidy = tidy(entries, false);
        assert_eq!(tidy.len(), 3);
        assert!(matches!(tidy[1], MenuEntry::Separator));
    }

    /// Its window would be drawn empty otherwise.
    #[gpui::test]
    fn a_submenu_that_is_left_closes_before_the_next_frame(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let group = |name: &str| {
            let children = vec![MenuEntry::Item(MenuItem::new("child", "child"))];
            MenuEntry::Item(MenuItem { submenu: Some(children), ..MenuItem::new(name.to_owned(), name.to_owned()) })
        };
        let items = vec![group("first"), group("second"), MenuEntry::Item(MenuItem::new("plain", "plain"))];
        let (menu, mut cx) = cx.add_window_view(|_, cx| PopupMenu::new(items, point(px(10.), px(10.)), cx));
        let cx = &mut cx;
        // The menu's own windows, of all with its owner's.
        let windows = |cx: &mut gpui::VisualTestContext| {
            (menu.read_with(cx, |menu, _| menu.windows.len()), cx.update(|_, cx| cx.windows().len() - 1))
        };
        let open_first = |cx: &mut gpui::VisualTestContext| {
            menu.update(cx, |menu, cx| menu.open_submenu(0, 0, cx));
            for _ in 0..3 {
                cx.run_until_parked_with_frame();
            }
        };
        open_first(cx);
        assert_eq!(windows(cx), (2, 2));
        // To an item without a submenu.
        menu.update(cx, |menu, cx| menu.hover_item(0, 2, false, cx));
        assert_eq!(windows(cx), (1, 1));
        // To another submenu, which opens in a window of its own.
        open_first(cx);
        assert_eq!(windows(cx), (2, 2));
        menu.update(cx, |menu, cx| menu.open_submenu(0, 1, cx));
        assert_eq!(windows(cx), (1, 1));
    }

    #[gpui::test]
    fn a_menu_taller_than_the_screen_scrolls(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let entries = |count: usize| (0..count).map(|index| MenuItem::new(index.to_string(), index.to_string())).collect::<Vec<_>>();
        let mut items = entries(100);
        items[99].submenu = Some(entries(2).into_iter().map(MenuEntry::Item).collect());
        let items = items.into_iter().map(MenuEntry::Item).collect();
        let (menu, mut cx) = cx.add_window_view(|_, cx| PopupMenu::new(items, point(px(10.), px(10.)), cx));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let screen = cx.update(|window, cx| f32::from(window.display(cx).expect("a screen").visible_bounds().size.height));
        let shown = |cx: &mut gpui::VisualTestContext| menu.read_with(cx, |menu, _| (menu.shift(0), menu.windows.len()));
        let wait = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.run_until_parked_with_frame();
                cx.advance_clock(EDGE_PERIOD);
            }
            cx.run_until_parked_with_frame();
        };
        let full = menu.read_with(cx, |menu, cx| level_height(&menu.entries, menu.look, cx));
        assert!(full > screen);
        assert_eq!(menu.read_with(cx, |menu, _| f32::from(menu.windows[0].place.bounds.size.height)), screen);
        // Not above its first item, nor past its last.
        menu.update(cx, |menu, cx| menu.scroll_level(0, -30., cx));
        assert_eq!(shown(cx), (0., 1));
        let bounds = menu.read_with(cx, |menu, _| menu.windows[0].place.bounds);
        let near_bottom = bounds.bottom_left() + point(px(20.), px(-4.));
        menu.update(cx, |menu, cx| menu.mouse_moved(near_bottom, false, cx));
        wait(cx);
        assert_eq!(shown(cx), (3. * EDGE_STEP, 1));
        menu.update(cx, |menu, cx| menu.mouse_moved(bounds.bottom_left() + point(px(20.), px(-40.)), false, cx));
        wait(cx);
        assert_eq!(shown(cx), (3. * EDGE_STEP, 1));
        menu.update(cx, |menu, cx| menu.scroll_level(0, full, cx));
        assert_eq!(shown(cx), (full - screen, 1));
        // The submenu of its last item is on the screen, and closes once the menu scrolls.
        menu.update(cx, |menu, cx| menu.choose(0, 99, None, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), (full - screen, 2));
        let bottom = menu.read_with(cx, |menu, _| f32::from(menu.windows[1].place.bounds.bottom()));
        assert!(bottom <= screen && bottom > screen - 100., "{bottom} of {screen}");
        menu.update(cx, |menu, cx| menu.scroll_level(0, -WHEEL_STEP, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(shown(cx), (full - screen - WHEEL_STEP, 1));
    }
}
