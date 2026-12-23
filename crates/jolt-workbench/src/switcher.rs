// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/recentFiles/frontend/src/com/intellij/platform/recentFiles/frontend/Switcher.kt
// - platform/recentFiles/frontend/src/com/intellij/platform/recentFiles/frontend/SwitcherActions.kt
// - platform/recentFiles/frontend/src/com/intellij/platform/recentFiles/frontend/SwitcherRendering.kt
// - platform/recentFiles/frontend/src/com/intellij/platform/recentFiles/frontend/SwitcherSpeedSearch.kt
// - platform/recentFiles/frontend/src/com/intellij/platform/recentFiles/frontend/frontendSwitcherItemsCollector.kt
// - platform/recentFiles/backend/src/com/intellij/platform/recentFiles/backend/BackendRecentFilePathContributor.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ui/JBListWithOpenInRightSplit.java
// - platform/platform-api/src/com/intellij/ui/components/WideSelectionListUI.java (getBackground)
// - platform/util/ui/src/com/intellij/ui/paint/PaintUtil.java (cutContainerText)
// - platform/util/ui/src/com/intellij/util/ui/StandardTrimmerStrategy.java

//! Recent Files and the Switcher: the tool windows and the files last used, side by side. Recent
//! Files stays until something is chosen, and typing narrows it down; the Switcher goes when the
//! key it was opened with is let go.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, Keystroke, Modifiers, MouseButton, ParentElement as _, Pixels, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px, size,
};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::list_selection::{self, ListSelection, Viewport};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::text_metrics::{FontMetrics, java_string_width};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActiveTheme as _, icon, strings::natural_compare};

pub(crate) const KEY_CONTEXT: &str = "Switcher";
/// `setDimensionServiceKey`.
const DIMENSION_KEY: &str = "SwitcherDM";
/// `JBUI.DialogSizes.medium`.
const MINIMUM_SIZE: gpui::Size<f32> = size(500., 350.);
/// The lists' border: above the first row and below the last.
const LIST_INSET: f32 = 5.;
/// The file list's scroll pane's least width, and both panes' height.
const FILES_MIN_WIDTH: f32 = 250.;
const PANE_MIN_HEIGHT: f32 = 100.;
/// `SwitcherListRenderer`'s border at a row's sides.
const ROW_INSET: f32 = 10.;
/// `SwitcherVirtualFile.prepareMainRenderer`'s icon gap.
const FILE_ICON_GAP: f32 = 4.;
/// `HorizontalLayout`'s gap in the header.
const HEADER_GAP: f32 = 5.;
/// The header's bottom line.
const HEADER_LINE: f32 = 1.;
/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`, the room of the split icon.
const SPLIT_BUTTON: f32 = 22.;
const SPLIT_ICON: f32 = 16.;
/// `IconLoader.getTransparentIcon`'s default.
const TRANSPARENT_ICON: f32 = 0.5;
/// `new SpeedSearchComparator(false, true)`.
const COMPARATOR: Comparator = Comparator::TREE;

/// A file's row (`SwitcherVirtualFile`).
#[derive(Clone)]
pub(crate) struct FileItem {
    pub path: PathBuf,
    pub name: SharedString,
    /// The folder, once another file of the project is known to have the same name (`pathText`).
    pub folder: String,
    pub icon: &'static str,
    /// Its status' color.
    pub color: Option<Hsla>,
    pub background: Option<Hsla>,
    pub has_problems: bool,
}

/// A tool window's row (`SwitcherToolWindow`).
#[derive(Clone)]
pub(crate) struct ToolItem {
    pub id: &'static str,
    pub title: SharedString,
    pub icon: &'static str,
    pub shortcut: Option<SharedString>,
    pub mnemonic: Option<char>,
}

#[derive(Clone)]
enum LeftItem {
    Tool(ToolItem),
    Locations,
}

/// What the switcher shows.
pub(crate) struct Items {
    /// The files last used, or last edited.
    pub files: Vec<FileItem>,
    pub edited: Vec<FileItem>,
    pub tools: Vec<ToolItem>,
    /// The selected editor's file.
    pub current: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenIn {
    Tab,
    RightSplit,
    NewWindow,
}

pub(crate) enum SwitcherEvent {
    Open(Vec<PathBuf>, OpenIn),
    ShowTool(&'static str),
    /// Recent Locations, or only the edited ones.
    Locations(bool),
    /// Go to File with a text that no recent file matches.
    FindFile(String),
    /// Take a file off the list (whether of the edited ones) and close its tabs.
    CloseFile(PathBuf, bool),
    HideTool(&'static str),
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Tools,
    Files,
}

/// One of the two lists.
struct List {
    /// The items shown, by their index in the whole list.
    shown: Vec<usize>,
    selection: ListSelection,
    hovered: Option<usize>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

impl List {
    fn new(count: usize, cx: &mut Context<Switcher>) -> Self {
        let scroll = ScrollHandle::new();
        let scrollbar = scrollbar::for_handle(&scroll, cx);
        Self { shown: (0..count).collect(), selection: ListSelection::new(), hovered: None, scroll, scrollbar }
    }
}

pub(crate) struct Switcher {
    root: PathBuf,
    items: Items,
    /// Recent Files, not the Switcher.
    recent: bool,
    only_edited: bool,
    /// The keys whose release chooses (`SwitcherLaunchEventParameters`), for the Switcher.
    held: Modifiers,
    tools: List,
    files: List,
    /// The most room the tool windows have taken.
    widest: Cell<f32>,
    /// The list with the focus.
    side: Side,
    /// The row a press was on, which a release chooses (`ClickListener`).
    pressed: Option<(Side, usize)>,
    /// Whether the pointer is over the hovered file's split icon.
    over_split: bool,
    search: SpeedSearch,
    /// The text the lists are filtered by.
    pattern: Option<String>,
    origin: Rc<Cell<gpui::Point<Pixels>>>,
    focus: FocusHandle,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    mouse: Entity<WindowMouse>,
    closed: bool,
    _keys: gpui::Subscription,
}

impl EventEmitter<SwitcherEvent> for Switcher {}

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default()
}

/// Sorts the tool windows as `collectToolWindows` does, giving each the key that chooses it
/// (`updateMnemonics`). `addForbiddenMnemonics` means to leave out the keys that move in the lists,
/// but `addShortcut` takes its marks for free keys.
pub(crate) fn assign_mnemonics(tools: &mut Vec<ToolItem>, number: impl Fn(&str) -> Option<char>) {
    let mut taken = HashSet::new();
    // `getIndexShortcut`: the digits, then the letters.
    let index_key = |index: u32| char::from_digit(index, 36).map(|c| c.to_ascii_uppercase());
    for tool in tools.iter_mut() {
        tool.mnemonic = number(tool.id).filter(|&key| taken.insert(key));
    }
    let mut next = 0;
    for tool in tools.iter_mut().filter(|tool| tool.mnemonic.is_none()) {
        let capital = tool.title.chars().find(|&c| c.is_uppercase() && taken.insert(c));
        tool.mnemonic = capital.or_else(|| {
            while let Some(key) = (next < 36).then(|| index_key(next)).flatten() {
                next += 1;
                if taken.insert(key) {
                    return Some(key);
                }
            }
            None
        });
    }
    tools.retain(|tool| tool.mnemonic.is_some());
    tools.sort_by(|a, b| a.mnemonic.cmp(&b.mnemonic).then_with(|| natural_compare(&a.title, &b.title)));
}

/// `BackendRecentFilePathContributor.getPathText`, for a file whose name another one has.
pub(crate) fn folder_text(root: &Path, path: &Path) -> String {
    let Some(folder) = path.parent() else { return String::new() };
    match folder.strip_prefix(root) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => crate::search_everywhere::user_home_relative(folder),
    }
}

/// `StandardTrimmerStrategy` with the dots at the left: the end of `text` that fits.
fn trim_left(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    const DOTS: &str = "...";
    if measure(text) <= width {
        return text.to_owned();
    }
    let room = width - measure(DOTS);
    let starts = text.char_indices().map(|(index, _)| index).chain([text.len()]);
    let start = if room > 0. { starts.into_iter().find(|&start| measure(&text[start..]) <= room) } else { None };
    format!("{DOTS}{}", &text[start.unwrap_or(text.len())..])
}

/// `PaintUtil.cutContainerText`: a path with folders from its middle left out until it fits.
fn cut_path(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    let full = measure(text);
    if full < width {
        return text.to_owned();
    }
    let separator = if text.contains('/') {
        '/'
    } else if cfg!(windows) && text.contains('\\') {
        '\\'
    } else if text.contains('.') {
        '.'
    } else if text.contains('-') {
        '-'
    } else {
        ' '
    };
    let mut parts: Vec<&str> = text.split(separator).filter(|part| !part.is_empty()).collect();
    let separator = separator.to_string();
    while parts.len() > 1 {
        let index = parts.len() / 2 - 1;
        parts.remove(index);
        if measure(&format!("{}...", parts.join(&separator))) < width {
            parts.insert(index, "...");
            return parts.join(&separator);
        }
    }
    let length = ((text.chars().count() as f32 * width / full) as usize).saturating_sub(1).max(3);
    jolt_ui::strings::shorten_text_with_symbol(text, length, length / 2, "\u{2026}")
}

/// Shows it over `window`. Without `held` keys it is Recent Files.
pub(crate) fn show(
    root: PathBuf,
    items: Items,
    only_edited: bool,
    held: Option<Modifiers>,
    forward: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Switcher> {
    let frame = window.window_handle();
    let recent = held.is_none();
    let popup = cx.new(|cx| Switcher::new(root.clone(), items, only_edited, held.unwrap_or_default(), frame, cx));
    if !recent && !forward {
        popup.update(cx, |popup, cx| popup.select_first_backward(cx));
    }
    let preferred = popup.update(cx, |popup, cx| popup.preferred_size(window, cx));
    // Recent Files comes back in the size it was left in, always in the middle.
    let stored = recent.then(|| jolt_settings::window_state::restore(&root, DIMENSION_KEY, window, cx)).flatten();
    let preferred = stored.map_or(preferred, |(_, bounds)| bounds.size.map(f32::from));
    // `showCenteredInCurrentWindow` places the preferred size, which the minimum then enlarges.
    let origin = popup_window::centered(window.bounds(), preferred, cx);
    let shown = preferred.max(&MINIMUM_SIZE);
    let bounds = Bounds::new(origin, shown.map(px));
    let mut options = popup_window::resizable_options(bounds, window.display(cx).map(|display| display.id()), MINIMUM_SIZE);
    options.is_resizable = recent;
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(window);
    let content = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        content.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            // The keys may have been let go before the window came up (`alreadyReleasedKeys`).
            cx.on_next_frame(window, |this, window, cx| this.modifiers_changed(popup_window::held_modifiers(window, cx), cx));
            cx.observe_window_activation(window, move |_, window, cx| {
                cx.notify();
                if window.is_window_active() {
                    return;
                }
                let _own = &owned;
                // Which window is active is known once that settles.
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    this.update_in(cx, |this, _, cx| {
                        if cx.active_window() != Some(own) {
                            this.close(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let focus = content.focus_handle(cx);
        window.focus(&focus, cx);
        content
    })
    .detach();
    popup
}

impl Switcher {
    fn new(root: PathBuf, items: Items, only_edited: bool, held: Modifiers, frame: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        // The shortcuts registered on the popup come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        let recent = !held.modified();
        let left = if items.tools.is_empty() { 0 } else { items.tools.len() + usize::from(recent) };
        let files = if only_edited { items.edited.len() } else { items.files.len() };
        let mut this = Self {
            root,
            recent,
            only_edited,
            held,
            tools: List::new(left, cx),
            files: List::new(files, cx),
            items,
            widest: Cell::new(0.),
            side: Side::Files,
            pressed: None,
            over_split: false,
            search: SpeedSearch::new(COMPARATOR),
            pattern: None,
            origin: Rc::default(),
            focus: cx.focus_handle(),
            frame,
            window: None,
            mouse: cx.new(|_| WindowMouse::default()),
            closed: false,
            _keys: keys,
        };
        this.select_initial();
        this.find_folders(cx);
        this
    }

    /// The first file that isn't the one being looked at.
    fn select_initial(&mut self) {
        let files = self.all_files();
        if files.is_empty() {
            return;
        }
        let first = self.items.current.as_ref() == Some(&files[0].path) && files.len() > 1;
        self.files.selection = ListSelection::single(usize::from(first));
    }

    /// Shift with the Switcher's key: `go` backward from the first selection.
    fn select_first_backward(&mut self, cx: &mut Context<Self>) {
        self.go(false, cx);
    }

    /// Looks for other files of the same names, whose rows then tell the folder.
    fn find_folders(&self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let names: HashSet<_> =
            self.items.files.iter().chain(&self.items.edited).filter_map(|file| file.path.file_name().map(ToOwned::to_owned)).collect();
        if names.is_empty() {
            return;
        }
        let task = cx.background_spawn(async move { crate::find_files::names_used_twice(&root, &names) });
        cx.spawn(async move |this, cx| {
            let twice = task.await;
            this.update(cx, |this, cx| {
                let root = &this.root;
                for file in this.items.files.iter_mut().chain(&mut this.items.edited) {
                    if file.path.file_name().is_some_and(|name| twice.contains(name)) {
                        file.folder = folder_text(root, &file.path);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn all_files(&self) -> &[FileItem] {
        if self.only_edited { &self.items.edited } else { &self.items.files }
    }

    fn left_item(&self, index: usize) -> LeftItem {
        self.items.tools.get(index).cloned().map_or(LeftItem::Locations, LeftItem::Tool)
    }

    fn list(&self, side: Side) -> &List {
        match side {
            Side::Tools => &self.tools,
            Side::Files => &self.files,
        }
    }

    fn list_mut(&mut self, side: Side) -> &mut List {
        match side {
            Side::Tools => &mut self.tools,
            Side::Files => &mut self.files,
        }
    }

    fn row_height(cx: &App) -> f32 {
        f32::from(jolt_ui::current_theme::list::row_height(cx.theme()))
    }

    fn viewport(&self, side: Side, cx: &App) -> Viewport {
        let list = self.list(side);
        Viewport {
            offset: -f32::from(list.scroll.offset().y),
            height: f32::from(list.scroll.bounds().size.height),
            row_height: Self::row_height(cx),
            rows: list.shown.len(),
            inset: LIST_INSET,
        }
    }

    /// Changes a list's selection, the other list's going, and scrolls to it.
    fn change(&mut self, side: Side, cx: &mut Context<Self>, change: impl FnOnce(&mut ListSelection, &mut Viewport)) {
        let mut viewport = self.viewport(side, cx);
        self.side = side;
        let list = self.list_mut(side);
        change(&mut list.selection, &mut viewport);
        list.scroll.set_offset(point(px(0.), px(-viewport.offset)));
        let other = self.list_mut(if side == Side::Files { Side::Tools } else { Side::Files });
        other.selection.clear();
        cx.notify();
    }

    /// The other list takes the focus, and the selection at the same row (`SwitcherListFocusAction`).
    fn focus_list(&mut self, side: Side, cx: &mut Context<Self>) {
        let count = self.list(side).shown.len();
        if side == self.side || (side == Side::Tools && self.items.tools.is_empty()) {
            return;
        }
        let from = self.list(self.side).selection.min();
        self.side = side;
        if count > 0 {
            let row = from.map_or(self.list(side).selection.min().unwrap_or(0), |row| row.min(count - 1));
            self.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
        }
        cx.notify();
    }

    /// Goes to the next or previous row, from the end of a list on in the other.
    pub(crate) fn go(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut side = self.side;
        let count = self.list(side).shown.len();
        let selected = self.list(side).selection.min();
        let next = match (selected, forward) {
            (None, true) => Some(0),
            (Some(row), true) => Some(row + 1),
            (Some(row), false) => row.checked_sub(1),
            (None, false) => None,
        };
        let row = match next.filter(|&row| row < count) {
            Some(row) => row,
            None => {
                if !self.tools.shown.is_empty() && !self.files.shown.is_empty() {
                    side = if side == Side::Files { Side::Tools } else { Side::Files };
                }
                if forward { 0 } else { self.list(side).shown.len().saturating_sub(1) }
            }
        };
        if row < self.list(side).shown.len() {
            self.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
        }
    }

    pub(crate) fn is_recent(&self) -> bool {
        self.recent
    }

    /// `updateFilesByCheckBox`.
    pub(crate) fn toggle_only_edited(&mut self, cx: &mut Context<Self>) {
        if !self.recent {
            return;
        }
        self.only_edited = !self.only_edited;
        let had_focus = self.side == Side::Files;
        self.files.selection.reset();
        self.filter(cx);
        if had_focus && self.files.selection.is_empty() {
            self.select_initial_shown();
        }
        cx.notify();
    }

    fn select_initial_shown(&mut self) {
        let files = self.all_files();
        let count = self.files.shown.len();
        let first = self.files.shown.first().map(|&index| &files[index].path);
        let second = first.is_some() && first == self.items.current.as_ref() && count > 1;
        if count > 0 {
            self.files.selection = ListSelection::single(usize::from(second));
        }
    }

    fn item_text(&self, side: Side, index: usize, cx: &App) -> String {
        match side {
            Side::Files => {
                let file = &self.all_files()[index];
                format!("{} {}", file.name, file.folder)
            }
            Side::Tools => match self.left_item(index) {
                LeftItem::Tool(tool) => format!("{} ", tool.title),
                LeftItem::Locations => format!("{} ", self.locations_text(cx)),
            },
        }
    }

    fn locations_text(&self, cx: &App) -> SharedString {
        message(if self.only_edited { "recent.locations.changed.locations" } else { "recent.locations.popup.title" }, cx)
    }

    /// Shows the items that match the text typed (`SwitcherSpeedSearch.wrap`), what is selected
    /// staying so.
    fn filter(&mut self, cx: &mut Context<Self>) {
        let matcher = self.pattern.as_ref().map(|pattern| COMPARATOR.matcher(pattern.trim()));
        for side in [Side::Tools, Side::Files] {
            let count = match side {
                Side::Files => self.all_files().len(),
                Side::Tools if self.items.tools.is_empty() => 0,
                Side::Tools => self.items.tools.len() + usize::from(self.recent),
            };
            let passes = |&index: &usize| matcher.as_ref().is_none_or(|m| m.matching_fragments(&self.item_text(side, index, cx)).is_some());
            let shown: Vec<usize> = (0..count).filter(passes).collect();
            let list = self.list_mut(side);
            let before = std::mem::replace(&mut list.shown, shown);
            let now = list.shown.clone();
            list.selection.remap(|row| before.get(row).and_then(|index| now.iter().position(|other| other == index)));
            list.hovered = None;
        }
        cx.notify();
    }

    /// The text typed changed: the lists narrow down, and the best match is selected.
    fn follow_search(&mut self, cx: &mut Context<Self>) {
        let text = self.search.text().map(str::to_owned);
        if text == self.pattern {
            return;
        }
        self.pattern = text;
        self.filter(cx);
        match self.pattern.clone() {
            Some(pattern) => {
                let found = self.find_element(&pattern, cx);
                self.update_search_selection(found, cx);
            }
            None if self.files.selection.is_empty() && self.tools.selection.is_empty() => {
                if self.element_count() > 0 {
                    self.select_element(0, cx);
                }
            }
            None => {}
        }
    }

    /// The shortcuts registered on the popup. Returns whether `stroke` is one.
    fn key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.recent { self.recent_key(stroke, cx) } else { self.switcher_key(stroke, cx) }
    }

    fn recent_key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let plain = !stroke.modifiers.modified();
        let searches = self.search.is_active();
        let is = |id: &str, cx: &App| ActionKeystrokes::matches(id, stroke, cx);
        if plain && stroke.key == "escape" && !searches {
            self.close(cx);
        } else if plain && stroke.key == "enter" {
            self.navigate(OpenIn::Tab, cx);
        } else if is("OpenInRightSplit", cx) {
            self.navigate(OpenIn::RightSplit, cx);
        } else if is("EditSourceInNewWindow", cx) {
            self.navigate(OpenIn::NewWindow, cx);
        } else if is("SwitcherRecentEditedChangedToggleCheckBox", cx) {
            self.toggle_only_edited(cx);
        } else if is("RecentLocations", cx) {
            self.close(cx);
            cx.emit(SwitcherEvent::Locations(false));
        } else if is("GotoNextError", cx) || is("GotoPreviousError", cx) {
            self.go_to_problem(is("GotoNextError", cx), cx);
        } else if !searches && is("$Delete", cx) {
            self.close_selected(cx);
        } else {
            return self.move_key(stroke, cx);
        }
        true
    }

    /// The Switcher's keys, with those that hold it open pressed.
    fn switcher_key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let (held, now) = (self.held, stroke.modifiers);
        let forward = !now.shift;
        if ActionKeystrokes::matches("Switcher", stroke, cx) {
            self.go(forward, cx);
            return true;
        }
        if (Modifiers { shift: false, ..now }) != held {
            return true;
        }
        match stroke.key.as_str() {
            "enter" => self.navigate(OpenIn::Tab, cx),
            "escape" => self.close(cx),
            "delete" | "backspace" => self.close_selected(cx),
            key => {
                let bare = Keystroke { modifiers: Modifiers::default(), key: key.to_owned(), key_char: None };
                if !self.move_key(stroke, cx) && !self.move_key(&bare, cx) {
                    let mut chars = key.chars();
                    let typed = chars.next().filter(|_| chars.next().is_none()).map(|c| c.to_ascii_uppercase());
                    if let Some(tool) = self.items.tools.iter().find(|tool| typed.is_some() && tool.mnemonic == typed) {
                        let id = tool.id;
                        self.close(cx);
                        cx.emit(SwitcherEvent::ShowTool(id));
                    }
                }
            }
        }
        true
    }

    /// The lists' own keys (`ScrollingUtil.installActions`, `SwitcherListFocusAction`).
    fn move_key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        // `ListMoveUpAction` and the others have the editor's shortcuts, Ctrl+N on macOS too.
        let editor = [("EditorUp", "up"), ("EditorDown", "down"), ("EditorPageUp", "pageup"), ("EditorPageDown", "pagedown")];
        let plain = editor.into_iter().find(|(id, _)| ActionKeystrokes::matches(id, stroke, cx)).map(|(_, key)| key);
        let stroke = &plain.map_or(stroke.clone(), |key| Keystroke { modifiers: Modifiers::default(), key: key.into(), key_char: None });
        let Modifiers { shift, control, alt, platform, .. } = stroke.modifiers;
        if alt || platform || control {
            return false;
        }
        let searches = self.search.is_active();
        let action = match (stroke.key.as_str(), shift) {
            ("left", false) => {
                self.focus_list(Side::Tools, cx);
                return true;
            }
            ("right", false) => {
                self.focus_list(Side::Files, cx);
                return true;
            }
            ("tab", _) => {
                self.focus_list(if self.side == Side::Files { Side::Tools } else { Side::Files }, cx);
                return true;
            }
            (key @ ("up" | "down" | "home" | "end"), false) if searches => return self.search_navigate(key, cx),
            (key @ ("up" | "down"), false) => {
                let direction = if key == "up" { -1 } else { 1 };
                self.change(self.side, cx, |selection, viewport| list_selection::move_cyclic(selection, viewport, direction));
                return true;
            }
            ("home", false) => "selectFirstRow",
            ("end", false) => "selectLastRow",
            ("pageup", false) => "scrollUp",
            ("pagedown", false) => "scrollDown",
            ("up", true) if self.recent => "selectPreviousRowExtendSelection",
            ("down", true) if self.recent => "selectNextRowExtendSelection",
            ("pageup", true) if self.recent => "scrollUpExtendSelection",
            ("pagedown", true) if self.recent => "scrollDownExtendSelection",
            _ => return false,
        };
        if matches!(stroke.key.as_str(), "pageup" | "pagedown") {
            self.hide_search(cx);
            self.follow_search(cx);
        }
        self.change(self.side, cx, |selection, viewport| _ = list_selection::perform(action, selection, viewport));
        true
    }

    /// `SwitcherProblemAction`: to the next or previous file with an error.
    fn go_to_problem(&mut self, forward: bool, cx: &mut Context<Self>) {
        let files = self.all_files();
        let count = self.files.shown.len();
        if count == 0 {
            return;
        }
        let lead = self.files.selection.lead().filter(|&row| row < count);
        let start = match forward {
            true => lead.map_or(0, |row| (row + 1) % count),
            false => lead.filter(|&row| row > 0).map_or(count - 1, |row| row - 1),
        };
        let found = (0..count)
            .map(|step| if forward { (start + step) % count } else { (start + count - step) % count })
            .find(|&row| files[self.files.shown[row]].has_problems);
        if let Some(row) = found {
            self.change(Side::Files, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
        }
    }

    fn selected_files(&self) -> Vec<PathBuf> {
        let files = self.all_files();
        self.files.selection.rows().filter_map(|row| self.files.shown.get(row)).map(|&index| files[index].path.clone()).collect()
    }

    /// `navigate`: opens what is selected.
    fn navigate(&mut self, open: OpenIn, cx: &mut Context<Self>) {
        let event = match self.side {
            _ if self.closed => return,
            Side::Files if !self.files.selection.is_empty() => SwitcherEvent::Open(self.selected_files(), open),
            Side::Tools if !self.tools.selection.is_empty() => {
                let items = self.tools.selection.rows().map(|row| self.left_item(self.tools.shown[row]));
                // The first tool window, else Recent Locations.
                let tool = items.into_iter().find_map(|item| match item {
                    LeftItem::Tool(tool) => Some(tool.id),
                    LeftItem::Locations => None,
                });
                tool.map_or(SwitcherEvent::Locations(self.only_edited), SwitcherEvent::ShowTool)
            }
            _ => match self.search.text().filter(|text| !text.is_empty()) {
                Some(text) => SwitcherEvent::FindFile(text.to_owned()),
                None => return self.close(cx),
            },
        };
        self.close(cx);
        cx.emit(event);
    }

    /// `closeTabOrToolWindow`: takes the selected files off and closes their tabs, or hides the
    /// tool windows.
    fn close_selected(&mut self, cx: &mut Context<Self>) {
        if self.side == Side::Tools {
            let selected: Vec<_> = self.tools.selection.rows().map(|row| self.left_item(self.tools.shown[row])).collect();
            for item in selected.into_iter().rev() {
                if let LeftItem::Tool(tool) = item {
                    cx.emit(SwitcherEvent::HideTool(tool.id));
                }
            }
            return;
        }
        let paths = self.selected_files();
        let Some(first) = self.files.selection.min() else { return };
        let edited = self.only_edited;
        let files = if edited { &mut self.items.edited } else { &mut self.items.files };
        files.retain(|file| !paths.contains(&file.path));
        for path in paths {
            cx.emit(SwitcherEvent::CloseFile(path, edited));
        }
        self.files.selection.reset();
        self.filter(cx);
        match self.files.shown.len() {
            // `intervalRemoved`: the tool windows take the focus from an empty list.
            0 => self.focus_list(Side::Tools, cx),
            count => self.files.selection = ListSelection::single(first.min(count - 1)),
        }
        cx.notify();
    }

    /// `SwitcherKeyReleaseListener`: letting go of the key that opened it chooses.
    fn modifiers_changed(&mut self, now: Modifiers, cx: &mut Context<Self>) {
        let held = self.held;
        let released = (held.control && !now.control) || (held.alt && !now.alt) || (held.platform && !now.platform);
        if released {
            self.navigate(OpenIn::Tab, cx);
        }
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        cx.emit(SwitcherEvent::Closed);
        let (window, frame, root, recent) = (self.window.take(), self.frame, self.root.clone(), self.recent);
        let Some(window) = window else { return };
        cx.defer(move |cx| {
            if recent {
                frame
                    .update(cx, |_, frame, cx| {
                        window.update(cx, |_, window, cx| jolt_settings::window_state::store(&root, DIMENSION_KEY, window, frame, cx)).ok()
                    })
                    .ok();
            }
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
    }

    fn header_insets(cx: &App) -> gpui::Edges<Pixels> {
        cx.theme().insets("ComplexPopup.Header.insets", jolt_ui::Insets::new(13, 20, 11, 15))
    }

    fn title(&self, cx: &App) -> SharedString {
        message(if self.recent { "title.popup.recent.files" } else { "window.title.switcher" }, cx)
    }

    /// The header's height: the title's, in its border, and the line.
    fn header_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::BOLD, cx);
        let insets = Self::header_insets(cx);
        metrics.height as f32 + f32::from(insets.top + insets.bottom) + HEADER_LINE
    }

    /// The path label's border and font size (`HintUtil.createAdComponent`).
    fn path_label(cx: &App) -> (gpui::Edges<Pixels>, Pixels) {
        let theme = cx.theme();
        let insets = theme.insets("Popup.Advertiser.borderInsets", jolt_ui::Insets::new(6, 20, 6, 20));
        (insets, jolt_ui::fonts::relative_size(theme.ui_font_size, theme.int("Popup.Advertiser.fontSizeOffset", -2)))
    }

    fn path_label_height(cx: &App) -> f32 {
        let (insets, size) = Self::path_label(cx);
        let metrics = FontMetrics::new(&cx.theme().ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        metrics.height as f32 + f32::from(insets.top + insets.bottom)
    }

    /// The selected row's status text.
    fn path_text(&self, cx: &App) -> String {
        let list = self.list(self.side);
        let Some(row) = list.selection.single_row() else { return String::new() };
        let Some(&index) = list.shown.get(row) else { return String::new() };
        match self.side {
            Side::Files => {
                let path = &self.all_files()[index].path;
                crate::search_everywhere::user_home_relative(path.parent().unwrap_or(path))
            }
            Side::Tools => match self.left_item(index) {
                LeftItem::Tool(tool) => {
                    let args = [tool.title.as_ref()];
                    ActionTexts::message("messages.IdeBundle", "recent.files.accessible.show.tool.window", &args, cx)
                        .unwrap_or_default()
                        .to_string()
                }
                LeftItem::Locations => {
                    let key = if self.only_edited { "edited" } else { "viewed" };
                    message(&format!("recent.files.accessible.open.recently.{key}.locations"), cx).to_string()
                }
            },
        }
    }

    /// What the parts would take together, with every row shown.
    fn preferred_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let theme = cx.theme();
        let height = |rows: usize| (rows as f32 * Self::row_height(cx) + 2. * LIST_INSET).max(PANE_MIN_HEIGHT);
        let lists = height(self.files.shown.len()).max(if self.items.tools.is_empty() { 0. } else { height(self.tools.shown.len()) });
        let files =
            self.all_files().iter().map(|file| self.file_cell(file, false, 0., window, cx).preferred_width(window, cx)).fold(0., f32::max)
                + ColoredCell::new(0.).preferred_width(window, cx)
                + 2. * ROW_INSET
                + SPLIT_BUTTON;
        let (insets, label_size) = Self::path_label(cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label = f32::from(java_string_width(&self.path_text(cx), &font, label_size, window)) + f32::from(insets.left + insets.right);
        let width = (self.tools_width(window, cx) + files.max(FILES_MIN_WIDTH)).max(label);
        size(width, Self::header_height(cx) + lists + Self::path_label_height(cx))
    }

    /// The tool windows' pane's width: its widest row's, and the line. It never gets narrower
    /// (`SwitcherScrollPane.getPreferredSize`).
    fn tools_width(&self, window: &Window, cx: &App) -> f32 {
        if self.items.tools.is_empty() {
            return 0.;
        }
        // `JList.getPreferredScrollableViewportSize` of an empty list.
        const EMPTY_WIDTH: f32 = 256.;
        let width = |&index: &usize| {
            let (main, extra) = self.left_cells(index, false, 0., window, cx);
            self.mnemonic_width(index, window, cx) + main.preferred_width(window, cx) + extra.preferred_width(window, cx) + 2. * ROW_INSET
        };
        let widest = self.tools.shown.iter().map(width).fold(0., f32::max);
        let widest = if self.tools.shown.is_empty() { EMPTY_WIDTH } else { widest } + 1.;
        self.widest.set(self.widest.get().max(widest));
        self.widest.get()
    }

    /// The room of the key that chooses a tool window: a "W" and `ActionsList.mnemonicIconGap`.
    fn mnemonic_width(&self, index: usize, window: &Window, cx: &App) -> f32 {
        if self.recent || index >= self.items.tools.len() {
            return 0.;
        }
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        f32::from(java_string_width("W", &font, theme.ui_font_size, window)) + theme.int("ActionsList.mnemonic.icon.gap", 6) as f32
    }

    /// A tool window's icon and name, and its shortcut.
    fn left_cells(&self, index: usize, selected: bool, height: f32, window: &Window, cx: &App) -> (ColoredCell, ColoredCell) {
        let theme = cx.theme();
        let active = popup_window::is_active(window, cx);
        let color =
            if selected { jolt_ui::jb_list::selection_foreground(theme, active) } else { theme.color_or("List.foreground", 0xD1D3D9) };
        let gap = theme.int("ActionsList.icon.gap", 6) as f32;
        let (main, shortcut) = match self.left_item(index) {
            LeftItem::Tool(tool) => {
                let shortcut = tool.shortcut.clone().filter(|_| self.recent);
                (ColoredCell::new(height).icon_gap(gap).icon(tool.icon).append(Fragment::new(tool.title, color)), shortcut)
            }
            LeftItem::Locations => {
                let shortcut = (!self.only_edited).then(|| ActionShortcuts::text("RecentLocations", cx)).flatten();
                (ColoredCell::new(height).icon_gap(gap).append(Fragment::new(self.locations_text(cx), color)), shortcut)
            }
        };
        // `SHORTCUT_ATTRIBUTES`.
        let grey = if selected { color } else { theme.color_chain(&["Component.infoForeground", "Label.infoForeground"], 0x868A91) };
        let extra = ColoredCell::new(height).append_all(shortcut.map(|text| Fragment::new(text, grey)));
        (jolt_ui::speed_search::highlight(main, 1, self.search.shown_matcher().as_deref()), extra)
    }

    /// A file's icon, name and, as far as it fits, folder.
    fn file_cell(&self, file: &FileItem, selected: bool, height: f32, window: &Window, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let active = popup_window::is_active(window, cx);
        let color = match (selected, file.color) {
            (true, _) => jolt_ui::jb_list::selection_foreground(theme, active),
            (false, Some(color)) => color,
            (false, None) => theme.color_or("List.foreground", 0xD1D3D9),
        };
        let mut name = Fragment::new(file.name.clone(), color);
        if file.has_problems {
            // `JBColor.red`.
            name = name.wave(gpui::rgb(if theme.is_dark() { 0xFF6464 } else { 0xFF0000 }).into());
        }
        let mut cell = ColoredCell::new(height).icon_gap(FILE_ICON_GAP).icon(file.icon).append(name);
        if !file.folder.is_empty() && height > 0. {
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            let measure = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
            let list = f32::from(self.files.scroll.bounds().size.width);
            let extra = ColoredCell::new(0.).preferred_width(window, cx);
            let room = list - extra - SPLIT_BUTTON - measure(&file.name) - FILE_ICON_GAP - SPLIT_ICON;
            if room > 0. {
                let grey = theme.color_chain(&["Component.infoForeground", "Label.infoForeground"], 0x868A91);
                cell = cell.append(Fragment::new(cut_path(&format!(" {}", file.folder), room, measure), grey));
            }
        }
        jolt_ui::speed_search::highlight(cell, 2, self.search.shown_matcher().as_deref())
    }

    fn press(&mut self, side: Side, row: usize, event: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        // `JBListWithOpenInRightSplit`: a press on the icon.
        if side == Side::Files && self.over_split && self.files.hovered == Some(row) {
            self.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
            return self.navigate(OpenIn::RightSplit, cx);
        }
        let Modifiers { shift, .. } = event.modifiers;
        let (toggle, shift) = (self.recent && event.modifiers.secondary(cx), self.recent && shift);
        self.pressed = (!toggle && !shift).then_some((side, row));
        self.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, toggle, shift));
    }

    /// `ClickListener.onClick`: a click with Alt opens in the split, as its double click does elsewhere.
    fn release(&mut self, side: Side, row: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        if self.pressed.take() == Some((side, row)) {
            self.navigate(if modifiers.alt { OpenIn::RightSplit } else { OpenIn::Tab }, cx);
        }
    }

    fn render_row(&self, side: Side, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = self.list(side);
        let index = list.shown[row];
        let selected = list.selection.contains(row);
        let first_selected = list.selection.min() == Some(row);
        let hovered = list.hovered == Some(row);
        let height = Self::row_height(cx);
        // `RenderingUtil.ALWAYS_PAINT_SELECTION_AS_FOCUSED`: while the window is active.
        let active = popup_window::is_active(window, cx);
        let theme = cx.theme();
        let hover_color = || theme.color_or("List.hoverBackground", if theme.is_dark() { 0x464A4D } else { 0xEDF5FC });
        let mut line = None;
        let (background, content) = match side {
            Side::Files => {
                let file = &self.all_files()[index];
                (
                    file.background,
                    div().flex_1().min_w_0().h_full().child(self.file_cell(file, selected, height, window, cx)).into_any_element(),
                )
            }
            Side::Tools => {
                let separated = index >= self.items.tools.len() && !selected;
                line = separated.then(|| jolt_ui::current_theme::window::separator(theme));
                let height = height - f32::from(u8::from(separated));
                let (main, extra) = self.left_cells(index, selected, height, window, cx);
                let extra_width = extra.preferred_width(window, cx);
                let key = self.items.tools.get(index).and_then(|tool| tool.mnemonic).filter(|_| !self.recent).map(|key| {
                    let color = if selected {
                        jolt_ui::jb_list::selection_foreground(theme, active)
                    } else {
                        theme.color_or("Component.infoForeground", 0x868A91)
                    };
                    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
                    let top = metrics.top_for_baseline(metrics.label_baseline(0, height as i32));
                    let text = div().absolute().top(top).line_height(metrics.line_height()).text_color(color).child(key.to_string());
                    // The key is underlined on Windows (`applyStylesForNumberMnemonic`).
                    let text = text.when(cfg!(windows), |text| text.underline());
                    div().relative().flex_none().h_full().w(px(self.mnemonic_width(index, window, cx))).child(text)
                });
                let content = div()
                    .size_full()
                    .flex()
                    .children(key)
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .child(div().flex_none().w(px(extra_width)).h_full().child(extra));
                (None, content.into_any_element())
            }
        };
        let background = match (selected, hovered) {
            (true, _) => Some(jolt_ui::jb_list::selection_background(theme, active)),
            (_, true) => Some(hover_color()),
            _ => background,
        };
        div()
            .id((if side == Side::Files { "switcher-file" } else { "switcher-tool" }, row))
            .relative()
            .w_full()
            .h(px(height))
            .px(px(ROW_INSET))
            .overflow_hidden()
            .children(background.map(|color| div().absolute().inset_0().bg(color)))
            .child(div().relative().size_full().when_some(line, |content, color| content.border_t_1().border_color(color)).child(content))
            .children(
                (side == Side::Files && (first_selected || hovered)).then(|| self.render_split_icon(row, first_selected, hovered, cx)),
            )
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                let list = this.list_mut(side);
                if *inside {
                    list.hovered = Some(row);
                } else if list.hovered == Some(row) {
                    list.hovered = None;
                    this.over_split = false;
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                // A drag selects the row it is over (`BasicListUI`).
                if event.dragging() && this.list(side).selection.lead() != Some(row) && this.side == side && this.pressed.is_some() {
                    this.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event, _, cx| this.press(side, row, event, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| this.release(side, row, event.modifiers, cx)),
            )
            .into_any_element()
    }

    /// The icon at the end of the hovered and the selected file's row.
    fn render_split_icon(&self, row: usize, selected: bool, hovered: bool, cx: &mut Context<Self>) -> AnyElement {
        let opaque = selected || (hovered && self.over_split);
        let image = icon("expui/general/splitVertically.svg").size(px(SPLIT_ICON));
        let image = if selected { image.dark() } else { image };
        let image = div().when(!opaque, |image| image.opacity(TRANSPARENT_ICON)).child(image);
        let tooltip = jolt_ui::help_tooltip::HelpTooltip::new(ActionTexts::text("OpenInRightSplit", None, cx).unwrap_or_default())
            .shortcut(ActionShortcuts::text("OpenInRightSplit", cx));
        let height = Self::row_height(cx);
        let button = div()
            .id(("switcher-split", row))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .child(image);
        div()
            .id(("switcher-split-room", row))
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                this.over_split = *inside;
                cx.notify();
            }))
            .absolute()
            .right_0()
            .top(px((height - SPLIT_BUTTON) / 2.))
            .size(px(SPLIT_BUTTON))
            .child(tooltip.wrap(button, ("switcher-split-tip", row)))
            .into_any_element()
    }

    fn render_list(&self, side: Side, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = self.list(side);
        let rows: Vec<_> = (0..list.shown.len()).map(|row| self.render_row(side, row, window, cx)).collect();
        let bounds = list.scroll.bounds().size.map(f32::from);
        let nothing = self.pattern.is_some() && self.files.shown.is_empty() && self.tools.shown.is_empty();
        let empty = list.shown.is_empty().then(|| match (side, nothing) {
            (Side::Files, true) => message("recent.files.speed.search.empty.text", cx),
            (Side::Tools, true) => SharedString::default(),
            (Side::Files, false) => message("recent.files.file.list.empty.text", cx),
            (Side::Tools, false) => message("recent.files.tool.window.list.empty.text", cx),
        });
        let empty = empty.filter(|text| !text.is_empty()).map(|text| jolt_ui::status_text::status_text(text, bounds, true, window, cx));
        let content = div()
            .id(if side == Side::Files { "switcher-files" } else { "switcher-tools" })
            .relative()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&list.scroll)
            .when(!list.shown.is_empty(), |content| content.py(px(LIST_INSET)))
            .children(rows)
            .children(empty);
        scrollbar::vertical_pane(content, &list.scroll, &list.scrollbar, cx).size_full().into_any_element()
    }

    fn render_header(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let insets = Self::header_insets(cx);
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::BOLD, cx);
        let top = metrics.top_for_baseline(f32::from(insets.top) as i32 + metrics.ascent);
        let title = div()
            .absolute()
            .left(insets.left)
            .top(top)
            .line_height(metrics.line_height())
            .font_weight(gpui::FontWeight::BOLD)
            .whitespace_nowrap()
            .child(self.title(cx));
        let right = self.recent.then(|| {
            let this = cx.entity();
            let label = message("recent.files.checkbox.label", cx);
            let check_box = CheckBox::new("switcher-only-edited", label, self.only_edited)
                .unfocusable()
                .on_toggle(move |_, _, cx| this.update(cx, |this, cx| this.toggle_only_edited(cx)));
            let shortcut =
                ActionShortcuts::text("SwitcherRecentEditedChangedToggleCheckBox", cx).map(|text| {
                    let theme = cx.theme();
                    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
                    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
                    let width = java_string_width(&text, &font, theme.ui_font_size, window);
                    let height = (Self::header_height(cx) - HEADER_LINE) as i32;
                    let top = metrics.top_for_baseline(metrics.label_baseline(0, height));
                    let color = theme.color_chain(&["Label.infoForeground"], 0x73767C);
                    div().relative().h_full().w(width).child(
                        div().absolute().top(top).line_height(metrics.line_height()).whitespace_nowrap().text_color(color).child(text),
                    )
                });
            div()
                .absolute()
                .right(insets.right)
                .top_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(HEADER_GAP))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(check_box))
                .children(shortcut)
        });
        let theme = cx.theme();
        div()
            .id("switcher-header")
            .relative()
            .flex_none()
            .h(px(Self::header_height(cx)))
            .bg(theme.color_chain(&["ComplexPopup.Header.background", "Popup.background"], 0x2B2D30))
            .border_b_1()
            .border_color(jolt_ui::current_theme::window::separator(theme))
            .when(self.recent, |header| header.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()))
            .child(title)
            .children(right)
            .into_any_element()
    }

    fn render_path_label(&self, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (insets, size) = Self::path_label(cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let room = f32::from(window.viewport_size().width) - f32::from(insets.left + insets.right);
        let text = trim_left(&self.path_text(cx), room, |text| f32::from(java_string_width(text, &font, size, window)));
        let top = metrics.top_for_baseline(f32::from(insets.top) as i32 + metrics.ascent);
        div()
            .relative()
            .flex_none()
            .h(px(Self::path_label_height(cx)))
            .bg(theme.color_chain(&["Popup.Advertiser.background", "SearchEverywhere.Advertiser.background"], 0x26282C))
            .child(
                div()
                    .absolute()
                    .left(insets.left)
                    .top(top)
                    .text_size(size)
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_chain(&["Popup.Advertiser.foreground", "SearchEverywhere.Advertiser.foreground"], 0x868A91))
                    .child(text),
            )
            .into_any_element()
    }
}

impl SpeedSearchHost for Switcher {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.search
    }

    fn can_search(&self) -> bool {
        self.recent
    }

    /// The files, then the tool windows.
    fn element_count(&self) -> usize {
        self.files.shown.len() + self.tools.shown.len()
    }

    fn element_text(&self, index: usize, cx: &App) -> Option<String> {
        let files = self.files.shown.len();
        Some(match index.checked_sub(files) {
            None => self.item_text(Side::Files, *self.files.shown.get(index)?, cx),
            Some(index) => self.item_text(Side::Tools, *self.tools.shown.get(index)?, cx),
        })
    }

    fn selected_element(&self) -> Option<usize> {
        let tool = self.tools.selection.min().map(|row| row + self.files.shown.len());
        tool.or_else(|| self.files.selection.min())
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        let files = self.files.shown.len();
        let (side, row) = if index < files { (Side::Files, index) } else { (Side::Tools, index - files) };
        self.change(side, cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
    }

    /// `SwitcherSpeedSearch.findElement`: the best match of the list with the focus, else of the other.
    fn find_element(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        let files = self.files.shown.len();
        let all = self.element_count();
        let ranges = if self.side == Side::Files { [0..files, files..all] } else { [files..all, 0..files] };
        let matcher = self.search.matcher(pattern);
        ranges.into_iter().find_map(|range| {
            let mut best: Option<(usize, i32)> = None;
            for index in range {
                let Some(text) = self.element_text(index, cx) else { continue };
                let Some(fragments) = matcher.matching_fragments(&text) else { continue };
                let degree = matcher.matching_degree_with_fragments(&text, false, Some(&fragments));
                if best.is_none_or(|(_, found)| found < degree) {
                    best = Some((index, degree));
                }
            }
            best.map(|(index, _)| index)
        })
    }
}

impl Focusable for Switcher {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Switcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_search(cx);
        let header = self.render_header(window, cx);
        let tools_width = self.tools_width(window, cx);
        let tools = (!self.items.tools.is_empty()).then(|| {
            let list = self.render_list(Side::Tools, window, cx);
            let line = cx.theme().color_chain(&["Popup.separatorColor", "Separator.separatorColor"], 0x393B40);
            div().flex_none().h_full().w(px(tools_width)).border_r_1().border_color(line).child(list)
        });
        let files = self.render_list(Side::Files, window, cx);
        let label = self.render_path_label(window, cx);
        let search = self.render_search_popup(self.origin.get(), window, cx);
        let (this, focus, origin) = (cx.entity(), self.focus.clone(), self.origin.clone());
        let input = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                origin.set(bounds.origin);
                window.handle_input(&focus, SpeedSearchInput(this), cx);
            },
        );
        let element = Self::with_speed_search(div().id("switcher"), cx).on_modifiers_changed(
            cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, cx| this.modifiers_changed(event.modifiers, cx)),
        );
        let theme = cx.theme();
        element
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.color_or("Popup.background", 0x2B2D30))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .child(input.absolute().top_0().left_0().size_full())
            .child(header)
            .child(div().flex_1().min_h_0().flex().children(tools).child(div().flex_1().min_w_0().h_full().child(files)))
            .child(label)
            .children(search)
            .children(self.recent.then(|| resize_zones(&self.mouse, MINIMUM_SIZE)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_windows_get_keys() {
        let tool = |id: &'static str| ToolItem { id, title: id.into(), icon: "", shortcut: None, mnemonic: None };
        let mut tools: Vec<_> = ["Terminal", "Project", "Tests", "Commit", "TODO"].map(tool).into();
        assign_mnemonics(&mut tools, |id| match id {
            "Project" => Some('1'),
            "Commit" => Some('0'),
            _ => None,
        });
        let keys: Vec<_> = tools.iter().map(|tool| (tool.id, tool.mnemonic.unwrap())).collect();
        // The Terminal has the only capital of Tests, which gets the first digit left.
        assert_eq!(keys, [("Commit", '0'), ("Project", '1'), ("Tests", '2'), ("TODO", 'O'), ("Terminal", 'T')]);
    }

    #[test]
    fn long_paths_are_cut() {
        let measure = |text: &str| text.chars().count() as f32;
        assert_eq!(cut_path(" src/a/b/c", 20., measure), " src/a/b/c");
        assert_eq!(cut_path("one/two/three/four", 18., measure), "one/.../three/four");
        assert_eq!(trim_left("/home/project/src", 9., measure), "...ct/src");
        assert_eq!(trim_left("/src", 9., measure), "/src");
    }

    #[test]
    fn folders_are_relative_to_the_project() {
        assert_eq!(folder_text(Path::new("/work"), Path::new("/work/src/a.rs")), "src");
        assert_eq!(folder_text(Path::new("/work"), Path::new("/work/a.rs")), "/work");
    }
}
