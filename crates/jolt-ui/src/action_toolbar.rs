// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionToolbarImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionUpdater.kt (removeUnnecessarySeparators)
// - platform/platform-api/src/com/intellij/openapi/actionSystem/ex/CheckboxAction.java (check_box_size)
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/ActionToolbar.java (DEFAULT_MINIMUM_BUTTON_SIZE)
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/AutoLayoutStrategy.kt
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/NoWrapLayoutStrategy.kt
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/RightActionsAdjusterStrategyWrapper.kt
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/WrapLayoutStrategy.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Toolbar.horizontalToolbarInsets)

//! A toolbar of action buttons (`ActionToolbarImpl`), horizontal or vertical: its insets, each
//! button in a cell of the minimum button size and its insets, separators between groups, the
//! buttons centered across a toolbar wider than it needs. A regular toolbar hides what does not fit
//! behind the expand icon at the end, and hovering that shows the whole toolbar in a popup over it.
//! Others go on one line that is cut off, or on several ([`ToolbarLayout`]).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Edges, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, RenderOnce, SharedString, Size, StatefulInteractiveElement as _, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, div, point, px, size,
};

use crate::action_button::{ActionButton, Cell};
use crate::action_button_with_text::ActionButtonWithText;
use crate::checkbox::CheckBox;
use crate::{ActiveTheme, Theme};

/// A horizontal toolbar's border (`JBUI.CurrentTheme.Toolbar.horizontalToolbarInsets`).
pub fn insets(theme: &Theme) -> Edges<f32> {
    toolbar_insets("ToolBar.horizontalToolbarInsets", theme)
}

/// A vertical toolbar's border (`verticalToolbarInsets`).
pub fn vertical_insets(theme: &Theme) -> Edges<f32> {
    toolbar_insets("ToolBar.verticalToolbarInsets", theme)
}

fn toolbar_insets(key: &str, theme: &Theme) -> Edges<f32> {
    let insets = theme.insets(key, crate::Insets::new(5, 7, 5, 7));
    Edges { top: insets.top.into(), right: insets.right.into(), bottom: insets.bottom.into(), left: insets.left.into() }
}

/// A button's cell: `DEFAULT_MINIMUM_BUTTON_SIZE` (22) with the button's insets, 2 along the
/// toolbar and 1 across it (`ActionToolbarImpl.getToolbarButtonInsets`): 26 along, 24 across.
pub const BUTTON_INSET_X: f32 = 2.;
pub const BUTTON_INSET_Y: f32 = 1.;
pub const BUTTON_WIDTH: f32 = MINIMUM_BUTTON_SIZE + 2. * BUTTON_INSET_X;
pub const BUTTON_HEIGHT: f32 = MINIMUM_BUTTON_SIZE + 2. * BUTTON_INSET_Y;
/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`.
pub const MINIMUM_BUTTON_SIZE: f32 = 22.;
/// The expand icon (`AllIcons.Ide.Link`, where hidden actions go) is 16 square.
pub const EXPAND_ICON_SIZE: f32 = 16.;
/// A horizontal toolbar's minimum height (`AutoLayoutStrategy.calcMinimumSize`): the expand icon or
/// a minimum button, the larger, in the insets.
pub fn minimum_height(theme: &Theme) -> f32 {
    let insets = insets(theme);
    EXPAND_ICON_SIZE.max(MINIMUM_BUTTON_SIZE) + insets.top + insets.bottom
}

/// A vertical toolbar's preferred width.
pub fn vertical_width(theme: &Theme) -> f32 {
    let insets = vertical_insets(theme);
    BUTTON_HEIGHT + insets.left + insets.right
}

/// The toolbar's preferred height.
pub fn height(theme: &Theme) -> f32 {
    let insets = insets(theme);
    BUTTON_HEIGHT + insets.top + insets.bottom
}

/// `MySeparator`'s preferred width (its length along the toolbar), and where its line goes: a gap
/// in from the button's edges, at the center of the width.
pub const SEPARATOR_WIDTH: f32 = 7.;
/// `getSeparatorHeight`: its length across the toolbar.
const SEPARATOR_LENGTH: f32 = 24.;
const SEPARATOR_GAP: f32 = 2.;
const SEPARATOR_CENTER: f32 = 3.;
/// The empty right border of a check box.
const CHECK_BOX_RIGHT: f32 = 9.;
/// The expand icon (`AllIcons.Ide.Link`, the New UI's chevron), whose room every item but the
/// last leaves.
pub(crate) const EXPAND_ICON: f32 = 16.;
const EXPAND_ICON_PATH: &str = "expui/general/chevronRight.svg";

type CustomItem = std::rc::Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// How a toolbar places its items (`ToolbarLayoutStrategy`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ToolbarLayout {
    /// On one line. What doesn't fit hides behind the arrow at the end (`AUTOLAYOUT_STRATEGY`).
    #[default]
    Auto,
    /// On one line that ends where the toolbar does, at its top however high it is (`NOWRAP_STRATEGY`).
    OneLine,
    /// On as many lines as it takes, but no more than about three (`WRAP_STRATEGY`).
    Lines,
}

#[derive(Clone)]
enum Item {
    Button(Box<ActionButton>),
    /// The button with the actions that are not on the toolbar (`mySecondaryActionsButton`).
    More(Box<ActionButton>),
    /// A button with a text, of this size.
    Text(Size<f32>, Box<ActionButtonWithText>),
    /// A component of its own (`CustomComponentAction`), this wide and this high, or as high as it likes.
    Custom(f32, Option<f32>, CustomItem),
    /// `MySeparator`, with the text it shows after the line and that one's width.
    Separator(Option<(SharedString, f32)>),
    /// The gap before a second toolbar at the panel's right end (`TreeActionsToolbarPanel`).
    Spacer,
}

#[derive(Clone)]
struct Entry {
    item: Item,
    /// `RightAlignedToolbarAction`.
    at_end: bool,
}

/// The size of a toolbar's buttons (`setMinimumButtonSize`) and the insets around each, along the toolbar and across it
/// (`setActionButtonBorder`).
#[derive(Clone, Copy)]
struct Buttons {
    least: Size<f32>,
    along: f32,
    across: f32,
    vertical: bool,
}

impl Buttons {
    const REGULAR: Self = Self {
        least: Size { width: MINIMUM_BUTTON_SIZE, height: MINIMUM_BUTTON_SIZE },
        along: BUTTON_INSET_X,
        across: BUTTON_INSET_Y,
        vertical: false,
    };

    /// `ActionButton.getPreferredSize`.
    fn cell(&self, button: &ActionButton) -> Cell {
        let (inset_x, inset_y) = if self.vertical { (self.across, self.along) } else { (self.along, self.across) };
        let icon = button.icon_extent();
        let size = size(self.least.width.max(icon) + 2. * inset_x, self.least.height.max(icon) + 2. * inset_y);
        Cell { size, inset_x, inset_y }
    }
}

/// What placing an item depends on.
#[derive(Clone, Copy, Debug)]
struct Slot {
    size: Size<f32>,
    at_end: bool,
    more: bool,
    /// Its own height isn't known: it gets the line's.
    fills_line: bool,
}

impl Entry {
    fn slot(&self, buttons: Buttons) -> Slot {
        let vertical = buttons.vertical;
        let size = match &self.item {
            Item::Button(button) => {
                let size = buttons.cell(button).size;
                size + gpui::size(button.arrow_width(), 0.)
            }
            Item::More(_) => size(MINIMUM_BUTTON_SIZE, MINIMUM_BUTTON_SIZE),
            Item::Text(size, _) => *size,
            Item::Custom(width, height, _) => size(*width, height.unwrap_or(BUTTON_HEIGHT)),
            Item::Separator(_) if vertical => size(SEPARATOR_LENGTH, SEPARATOR_WIDTH),
            Item::Separator(None) => size(SEPARATOR_WIDTH, SEPARATOR_LENGTH),
            Item::Separator(Some((_, width))) => size(SEPARATOR_WIDTH + 2. * SEPARATOR_GAP + width, SEPARATOR_LENGTH),
            Item::Spacer => Size::default(),
        };
        let fills_line = matches!(self.item, Item::Custom(_, None, _));
        Slot { size, at_end: self.at_end, more: matches!(self.item, Item::More(_)), fills_line }
    }

    fn set_in_place(&mut self) {
        if let Item::Button(button) = &mut self.item {
            **button = button.clone().in_place();
        }
    }

    /// The item in the popup, whose buttons act in the toolbar's own window. That one's separators have no texts.
    fn for_popup(&self, owner: AnyWindowHandle, shift: Point<Pixels>) -> Self {
        let item = match self.item.clone() {
            Item::Button(button) => Item::Button(Box::new(button.for_owner(owner, shift))),
            Item::More(button) => Item::More(Box::new(button.for_owner(owner, shift))),
            Item::Text(size, button) => Item::Text(size, Box::new(button.for_owner(owner, shift))),
            Item::Separator(_) => Item::Separator(None),
            item => item,
        };
        Self { item, at_end: self.at_end }
    }

    /// The item at its place, in a toolbar whose highest item, or widest in a vertical one, is `across`.
    fn render_at(self, place: Bounds<f32>, buttons: Buttons, across: f32, window: &mut Window, cx: &mut App) -> AnyElement {
        let room = div().absolute().left(px(place.origin.x)).top(px(place.origin.y)).w(px(place.size.width)).h(px(place.size.height));
        let room = room.flex().items_center().justify_center();
        match self.item {
            Item::Button(button) => {
                let mut cell = buttons.cell(&button);
                cell.size = size(place.size.width - button.arrow_width(), place.size.height);
                room.child(button.cell(cell)).into_any_element()
            }
            Item::More(button) => room.child(button.cell(Cell { size: place.size, inset_x: 0., inset_y: 0. })).into_any_element(),
            Item::Text(_, button) => room.child(button.width(place.size.width)).into_any_element(),
            Item::Custom(_, _, render) => {
                room.child(div().flex_none().w(px(place.size.width)).child(render(window, cx))).into_any_element()
            }
            Item::Separator(title) => {
                // `MySeparator.paintComponent`: the line starts a gap in and ends three pixels before the highest button would.
                let (theme, long) = (cx.theme(), if buttons.vertical { place.size.width } else { place.size.height });
                let line = (across - 2. * SEPARATOR_GAP).min(long - SEPARATOR_GAP);
                let color = crate::current_theme::action_button::separator(theme);
                let stroke = div().absolute().bg(color);
                let stroke = match buttons.vertical {
                    true => stroke.left(px(SEPARATOR_GAP)).top(px(SEPARATOR_CENTER)).w(px(line)).h(px(1.)),
                    false => stroke.left(px(SEPARATOR_CENTER)).top(px(SEPARATOR_GAP)).w(px(1.)).h(px(line)),
                };
                let title = title.filter(|_| !buttons.vertical).map(|(title, _)| {
                    let (family, size) = (&theme.ui_font_family, separator_font_size(theme));
                    let metrics = crate::text_metrics::FontMetrics::new(family, size, gpui::FontWeight::NORMAL, cx);
                    let top = ((place.size.height as i32 - metrics.height) / 2) as f32;
                    div()
                        .absolute()
                        .left(px(3. * SEPARATOR_GAP + SEPARATOR_CENTER))
                        .top(px(top) + metrics.top_for_baseline(metrics.ascent))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .font(crate::fonts::painter_font(family))
                        .text_size(size)
                        .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                        .child(title)
                });
                room.child(stroke).children(title).into_any_element()
            }
            Item::Spacer => gpui::Empty.into_any_element(),
        }
    }
}

/// A separator between components that are no [`ActionToolbar`]'s items, `height` high in a toolbar with a taller one: its line goes
/// down to its end.
pub fn separator(height: f32, color: gpui::Hsla) -> gpui::Div {
    let line = div().absolute().left(px(SEPARATOR_CENTER)).top(px(SEPARATOR_GAP)).bottom_0().w(px(1.));
    div().relative().flex_none().w(px(SEPARATOR_WIDTH)).h(px(height)).child(line.bg(color))
}

/// `JBUI.Fonts.toolbarSmallComboBoxFont`: a label's font of 11 where that is 13.
fn separator_font_size(theme: &Theme) -> Pixels {
    px((f32::from(theme.ui_font_size) * 11. / 13.).round())
}

/// How a toolbar lays its items out.
#[derive(Clone, Copy)]
struct Placing {
    layout: ToolbarLayout,
    /// Every item gets the size of the largest (`EQUAL_SIZE_NOWRAP_STRATEGY`, `EQUAL_SIZE_WRAP_STRATEGY`).
    equal: bool,
    /// An item but the last leaves room for the arrow (`isReservePlaceAutoPopupIcon`).
    room_for_arrow: bool,
    insets: Edges<f32>,
    buttons: Buttons,
}

/// Widths of texts don't add up exactly.
const TOLERANCE: f32 = 0.01;

impl Placing {
    /// The highest item of a horizontal toolbar, or the widest of a vertical one.
    fn across(&self, slots: &[Slot]) -> f32 {
        slots.iter().map(|slot| if self.buttons.vertical { slot.size.width } else { slot.size.height }).fold(0., f32::max)
    }

    /// Where the items go in a toolbar of this size, `None` for those that hide (`RightActionsAdjusterStrategyWrapper`).
    fn place(&self, slots: &[Slot], area: Size<f32>) -> Vec<Option<Bounds<f32>>> {
        let mut places = self.place_in_order(slots, area);
        if !self.buttons.vertical {
            // The first item stays where it is.
            let mut taken = self.insets.right;
            for index in (1..slots.len()).rev().filter(|index| slots[*index].at_end) {
                let Some(place) = &mut places[index] else { continue };
                taken += place.size.width;
                place.origin.x = area.width - taken;
            }
        }
        places
    }

    /// The same without moving those at the end (`ToolbarLayoutStrategy.calculateBounds`).
    fn place_in_order(&self, slots: &[Slot], area: Size<f32>) -> Vec<Option<Bounds<f32>>> {
        let vertical = self.buttons.vertical;
        let turned = |size: Size<f32>| if vertical { gpui::size(size.height, size.width) } else { size };
        let insets = self.insets;
        let (start, end, side, far) = match vertical {
            true => (insets.top, insets.bottom, insets.left, insets.right),
            false => (insets.left, insets.right, insets.top, insets.bottom),
        };
        let area = turned(area);
        // From here the width is along the toolbar and the height across it.
        let mut sizes: Vec<Size<f32>> = slots.iter().map(|slot| turned(slot.size)).collect();
        let most = sizes.iter().fold(Size::default(), |most: Size<f32>, size| most.max(size));
        if self.equal {
            sizes.fill(most);
        }
        let room = area.width - start - end;
        let count = slots.len();
        let middle = |line: f32, height: f32| ((line - height) / 2.).floor();
        let mut places = Vec::with_capacity(count);
        // The line an item is on, for one whose own height isn't known.
        let mut line = (0., most.height);
        match self.layout {
            ToolbarLayout::Auto => {
                // A vertical toolbar's items are not centered.
                let height = if vertical { 0. } else { most.height.max(area.height - side - far) };
                line.1 = most.height.max(height);
                let (mut at, mut full) = (0., false);
                for (index, size) in sizes.iter().enumerate() {
                    let arrow = if index + 1 == count || !self.room_for_arrow { 0. } else { EXPAND_ICON };
                    full |= at + size.width + arrow > room + TOLERANCE;
                    let x = if slots[index].more { room - size.width } else { at };
                    places.push((!full).then(|| Bounds::new(point(x, middle(height, size.height).max(0.)), *size)));
                    at += size.width;
                }
            }
            ToolbarLayout::OneLine => {
                let top = if self.equal { ((area.height - most.height) / 2.).trunc() } else { 0. };
                let mut at = 0.;
                for size in &sizes {
                    places.push(Some(Bounds::new(point(at, top + middle(most.height, size.height)), *size)));
                    at += size.width;
                }
            }
            ToolbarLayout::Lines => {
                let row = self.longest_line(slots, &sizes, room);
                let (mut at, mut top) = (0., 0.);
                for size in &sizes {
                    if at + size.width > row + TOLERANCE {
                        (at, top) = (0., top + most.height);
                    }
                    places.push(Some(Bounds::new(point(at, top + middle(most.height, size.height)), *size)));
                    at += size.width;
                }
            }
        }
        for (place, slot) in places.iter_mut().zip(slots) {
            let Some(place) = place else { continue };
            if slot.fills_line {
                let top =
                    if self.layout == ToolbarLayout::Lines { place.origin.y - middle(most.height, place.size.height) } else { line.0 };
                (place.origin.y, place.size.height) = (top, line.1);
            }
            place.origin = place.origin + point(start, side);
            if vertical {
                *place = Bounds::new(point(place.origin.y, place.origin.x), gpui::size(place.size.height, place.size.width));
            }
        }
        places
    }

    /// The length of a line (`WrapLayoutStrategy.getMaxRowWidth`): the room there is, but at least a third of what as many of the
    /// smallest buttons take, less what stands at the end.
    fn longest_line(&self, slots: &[Slot], sizes: &[Size<f32>], room: f32) -> f32 {
        let vertical = self.buttons.vertical;
        let least = if vertical { self.buttons.least.height } else { self.buttons.least.width };
        let least = if self.equal { sizes.first().map_or(0., |size| size.width) } else { least };
        let row = room.max((slots.len() as f32 * least / 3.).floor());
        let at_end = slots.iter().zip(sizes).filter(|(slot, _)| slot.at_end && !vertical);
        row - at_end.map(|(_, size)| size.width).sum::<f32>()
    }

    /// The size of the items with the insets (`calcPreferredSize`): of those in lines as wide as this room, of others on one line.
    fn preferred(&self, slots: &[Slot], area: Size<f32>) -> Size<f32> {
        let (mut from, mut to) = (point(f32::MAX, f32::MAX), point(0_f32, 0_f32));
        // That button stands right after the others where the room has no end.
        let slots: Vec<Slot> = slots.iter().map(|slot| Slot { more: false, ..*slot }).collect();
        let layout = if self.layout == ToolbarLayout::Lines { ToolbarLayout::Lines } else { ToolbarLayout::OneLine };
        for place in (Self { layout, ..*self }).place_in_order(&slots, area).into_iter().flatten() {
            (from, to) = (from.min(&place.origin), to.max(&place.bottom_right()));
        }
        size((to.x - from.x).max(0.) + self.insets.left + self.insets.right, (to.y - from.y).max(0.) + self.insets.top + self.insets.bottom)
    }
}

/// The overflow popup (`myPopup`), while it shows.
#[derive(Default)]
struct ToolbarState {
    popup: Option<OverflowPopup>,
}

struct OverflowPopup {
    view: Entity<PopupToolbar>,
    /// Its window, once open.
    window: Option<WindowHandle<PopupToolbar>>,
    /// Where it shows on the screen, and the toolbar and the expand icon's space it showed for.
    bounds: Bounds<Pixels>,
    toolbar: Bounds<Pixels>,
    expand: Bounds<Pixels>,
}

impl ToolbarState {
    /// `hidePopup`.
    fn close(&mut self, cx: &mut App) {
        if let Some(window) = self.popup.take().and_then(|popup| popup.window) {
            cx.defer(move |cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        }
    }

    /// `setCancelOnMouseOutCallback`: the popup closes once the mouse, at `pointer` on the screen,
    /// is over neither it nor the expand icon's space, unless a popup of its own is open
    /// (`isActionPopupStackEmpty`).
    fn mouse_moved(&mut self, pointer: Point<Pixels>, cx: &mut App) {
        let Some(popup) = &self.popup else { return };
        let parent = popup.window.is_some_and(|window| crate::popup_window::owns_popup(window.window_id()));
        if !parent && !popup.expand.contains(&pointer) && !popup.bounds.contains(&pointer) {
            self.close(cx);
        }
    }
}

/// `showAutoPopup`: shows `items`, laid out in full in a horizontal toolbar with this one's border
/// and background, at `bounds` on the screen, in a popup window that takes no focus.
fn show_auto_popup(
    state: &Entity<ToolbarState>,
    (items, insets): (Vec<Entry>, Edges<f32>),
    bounds: Bounds<Pixels>,
    toolbar: Bounds<Pixels>,
    expand: Bounds<Pixels>,
    owner: &mut Window,
    cx: &mut App,
) {
    if state.read(cx).popup.is_some() {
        return;
    }
    let border = crate::popup_window::default_content_border(cx);
    let inset = px(2. * crate::popup_window::border_inset(border));
    let mut bounds = Bounds::new(crate::popup_window::shown_at(bounds.origin, border), bounds.size + gpui::size(inset, inset));
    // `setMovable(true)`: fitted on the screen.
    if let Some(allowed) = crate::popup_window::allowed_bounds(owner, cx) {
        crate::help_tooltip::move_to_fit(&mut bounds, allowed);
    }
    let (owner_window, owner_origin) = (owner.window_handle(), owner.bounds().origin);
    let view = cx.new(|_| PopupToolbar { items, insets, state: state.downgrade(), owner: owner_window, owner_origin });
    state.update(cx, |state, _| state.popup = Some(OverflowPopup { view: view.clone(), window: None, bounds, toolbar, expand }));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        kind: crate::popup_window::kind(owner),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let root = view.clone();
    let task = cx.open_window(options, move |window, cx| {
        let border = crate::popup_window::default_border(cx);
        crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        // `setFocusable(false)`.
        crate::drag_image::make_unfocusable(window);
        root
    });
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        cx.update(|cx| {
            let kept = state.update(cx, |state, _| match &mut state.popup {
                Some(popup) if popup.view == view => {
                    popup.window = Some(window);
                    true
                }
                _ => false,
            });
            if !kept.unwrap_or(false) {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            }
        });
    })
    .detach();
}

/// `PopupToolbar`: the toolbar in the popup. Its actions run in the toolbar's own window.
struct PopupToolbar {
    items: Vec<Entry>,
    /// Those of the toolbar it belongs to (`setBorder(myParent.border)`).
    insets: Edges<f32>,
    state: gpui::WeakEntity<ToolbarState>,
    owner: AnyWindowHandle,
    owner_origin: Point<Pixels>,
}

impl Render for PopupToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shift = window.bounds().origin - self.owner_origin;
        let items: Vec<Entry> = self.items.iter().map(|entry| entry.for_popup(self.owner, shift)).collect();
        let (placing, slots) = (popup_placing(self.insets), slots(&items, Buttons::REGULAR));
        let across = placing.across(&slots);
        let places = placing.place(&slots, window.viewport_size().map(f32::from));
        let items: Vec<AnyElement> = items
            .into_iter()
            .zip(places)
            .filter_map(|(item, place)| Some(item.render_at(place?, Buttons::REGULAR, across, window, cx)))
            .collect();
        let background = cx.theme().color_or("Panel.background", 0x191A1C);
        let content = div()
            .id("toolbar-popup")
            .size_full()
            .relative()
            .children(items)
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if !*hovered {
                    let pointer = window.bounds().origin + window.mouse_position();
                    this.state.update(cx, |state, cx| state.mouse_moved(pointer, cx)).ok();
                }
            }))
            // `onOtherActionPerformed`: it closes as an action runs, but for one that opened a
            // popup of its own.
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    let (own, state) = (window.window_handle().window_id(), this.state.clone());
                    cx.defer(move |cx| {
                        if !crate::popup_window::owns_popup(own) {
                            state.update(cx, |state, cx| state.close(cx)).ok();
                        }
                    });
                }),
            );
        div().size_full().bg(background).child(crate::popup_window::bordered(crate::popup_window::default_content_border(cx), content))
    }
}

thread_local! {
    /// What is being laid out is in a tool window on the right.
    static ON_THE_RIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The content of a tool window. In one on the right a horizontal toolbar's popup ends where the toolbar does, and starts further to
/// the left (`ActionToolbarImpl.showAutoPopup`).
pub fn in_tool_window(on_the_right: bool, content: impl IntoElement) -> impl IntoElement {
    InToolWindow { on_the_right, content: content.into_any_element() }
}

struct InToolWindow {
    on_the_right: bool,
    content: AnyElement,
}

impl gpui::Element for InToolWindow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.content.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Toolbars are built here, once their room is known.
        let before = ON_THE_RIGHT.replace(self.on_the_right);
        self.content.prepaint(window, cx);
        ON_THE_RIGHT.set(before);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.content.paint(window, cx);
    }
}

/// The room of a check box in a toolbar (`CheckboxAction.createCheckboxComponent`): the box with its text and a border at the right.
pub fn check_box_size(text: &str, window: &Window, cx: &App) -> Size<f32> {
    size(CheckBox::width(text, window, cx) + CHECK_BOX_RIGHT, crate::checkbox::ICON_SIZE)
}

/// A check box in its room.
pub fn in_toolbar(room: Size<f32>, check_box: CheckBox) -> AnyElement {
    div().flex_none().w(px(room.width)).h(px(room.height)).child(check_box).into_any_element()
}

fn slots(items: &[Entry], buttons: Buttons) -> Vec<Slot> {
    items.iter().map(|item| item.slot(buttons)).collect()
}

/// How the popup is laid out: on one line, with buttons of the regular size whatever the toolbar's are.
fn popup_placing(insets: Edges<f32>) -> Placing {
    Placing { layout: ToolbarLayout::OneLine, equal: false, room_for_arrow: true, insets, buttons: Buttons::REGULAR }
}

#[derive(IntoElement)]
pub struct ActionToolbar {
    id: ElementId,
    items: Vec<Entry>,
    /// The height it is laid out at, when not its preferred one.
    height: Option<f32>,
    /// Where the owner sets the toolbar's border.
    insets: Option<Edges<f32>>,
    layout: ToolbarLayout,
    equal: bool,
    room_for_arrow: bool,
    buttons: Buttons,
    in_place: bool,
    /// Its least width has room for the first item (`AutoLayoutStrategy.myForceShowFirstComponent`).
    keeps_first: bool,
    /// The items added from now on stand at the end.
    at_end: bool,
}

impl ActionToolbar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            height: None,
            insets: None,
            layout: ToolbarLayout::Auto,
            equal: false,
            room_for_arrow: true,
            buttons: Buttons::REGULAR,
            in_place: false,
            keeps_first: false,
            at_end: false,
        }
    }

    /// A toolbar whose owner sets its border (`component.border`), in place of the toolbar insets.
    pub fn insets(mut self, insets: Edges<f32>) -> Self {
        self.insets = Some(insets);
        self
    }

    /// The same for a horizontal toolbar: `left` and `right` across it, none along.
    pub fn insets_x(self, left: f32, right: f32) -> Self {
        self.insets(Edges { left, right, top: 0., bottom: 0. })
    }

    /// How the items are placed (`setLayoutStrategy`). A toolbar in several lines is as high as they are, and as wide as its parent.
    pub fn layout(mut self, layout: ToolbarLayout) -> Self {
        self.layout = layout;
        self
    }

    /// Every item gets the size of the largest one, on one line or on several.
    pub fn equal_sizes(mut self) -> Self {
        self.equal = true;
        self
    }

    /// Items are not hidden to make room for the arrow, which then covers the last one shown (`setReservePlaceAutoPopupIcon`).
    pub fn no_room_for_arrow(mut self) -> Self {
        self.room_for_arrow = false;
        self
    }

    /// The least width has room for the first item too, not only for the arrow (`autoLayoutStrategy(showFirst)`).
    pub fn keeps_first(mut self) -> Self {
        self.keeps_first = true;
        self
    }

    /// The least size of a button within its insets (`setMinimumButtonSize`), [`MINIMUM_BUTTON_SIZE`] square otherwise.
    pub fn button_size(mut self, least: Size<f32>) -> Self {
        self.buttons.least = least;
        self
    }

    /// The insets of a button at each side along the toolbar and across it (`setActionButtonBorder`).
    pub fn button_insets(mut self, along: f32, across: f32) -> Self {
        (self.buttons.along, self.buttons.across) = (along, across);
        self
    }

    /// A toolbar in the middle of something else (`setMiniMode`): buttons as large as their icons and without a background, no
    /// insets, on one line.
    pub fn small(mut self) -> Self {
        self.in_place = true;
        self.layout(ToolbarLayout::OneLine).button_size(Size::default()).insets(Edges::default())
    }

    fn insets_in(&self, theme: &Theme) -> Edges<f32> {
        self.insets.unwrap_or_else(|| if self.buttons.vertical { vertical_insets(theme) } else { insets(theme) })
    }

    fn placing(&self, theme: &Theme) -> Placing {
        let (layout, equal, room_for_arrow) = (self.layout, self.equal, self.room_for_arrow);
        Placing { layout, equal, room_for_arrow, insets: self.insets_in(theme), buttons: self.buttons }
    }

    /// The items that show something, the first toolbar's and those of a second one after a [`Self::spacer`].
    fn halves(&self) -> (Vec<Entry>, Vec<Entry>) {
        let kept = |index: &usize| !self.is_unnecessary(*index);
        let mut left: Vec<Entry> = (0..self.items.len()).filter(kept).map(|index| self.items[index].clone()).collect();
        let split = left.iter().position(|entry| matches!(entry.item, Item::Spacer)).unwrap_or(left.len());
        let right = left.split_off(split).into_iter().skip(1).collect();
        (left, right)
    }

    /// The size the items take on one line with the insets.
    pub fn preferred_size(&self, theme: &Theme) -> Size<f32> {
        let (left, right) = self.halves();
        let placing = Placing { layout: ToolbarLayout::OneLine, ..self.placing(theme) };
        let of = |items: &[Entry]| placing.preferred(&slots(items, self.buttons), Size::default());
        let mut whole = of(&left);
        if self.has_second() {
            let second = of(&right);
            whole = match self.buttons.vertical {
                true => size(whole.width.max(second.width), whole.height + second.height),
                false => size(whole.width + second.width, whole.height.max(second.height)),
            };
        }
        whole
    }

    fn has_second(&self) -> bool {
        self.items.iter().any(|entry| matches!(entry.item, Item::Spacer))
    }

    /// The width the items take with the insets, laid out in full.
    pub fn preferred_width(&self, theme: &Theme) -> f32 {
        self.preferred_size(theme).width
    }

    /// The least width the toolbar is laid out at (`calcMinimumSize`): the expand icon in the insets, or nothing without items and
    /// where they are cut off.
    pub fn minimum_width(&self, theme: &Theme) -> f32 {
        if self.items.is_empty() || self.layout != ToolbarLayout::Auto {
            return 0.;
        }
        let insets = self.insets_in(theme);
        let first = if self.keeps_first { self.items[0].slot(self.buttons).size.width } else { 0. };
        let arrow = if self.keeps_first && self.items.len() == 1 { 0. } else { EXPAND_ICON_SIZE };
        insets.left + first + arrow + insets.right
    }

    /// Whether an item is a separator with nothing before it, or nothing but another one after it, in its toolbar
    /// (`ActionUpdater.removeUnnecessarySeparators`).
    fn is_unnecessary(&self, index: usize) -> bool {
        let is_end = |entry: Option<&Entry>| entry.is_none_or(|entry| matches!(entry.item, Item::Spacer));
        let is_separator = |entry: &&Entry| matches!(entry.item, Item::Separator(_));
        let next = self.items.get(index + 1);
        let before = self.items[..index].iter().rev().find(|entry| !is_separator(entry));
        is_separator(&&self.items[index]) && (is_end(next) || next.is_some_and(|next| is_separator(&next)) || is_end(before))
    }

    /// A vertical toolbar (`SwingConstants.VERTICAL`), as tall as its panel.
    pub fn vertical(mut self) -> Self {
        self.buttons.vertical = true;
        self
    }

    /// The height the toolbar is laid out at, when its panel makes it taller than it needs, or lower.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    fn item(mut self, item: Item) -> Self {
        self.items.push(Entry { item, at_end: self.at_end });
        self
    }

    /// A button, in its cell.
    pub fn button(self, button: ActionButton) -> Self {
        self.item(Item::Button(Box::new(button)))
    }

    /// The button that opens a menu of what isn't on the toolbar itself (`setAsSecondary`), at its end where that hides what
    /// doesn't fit, after the others elsewhere. The last item.
    pub fn more(self, button: ActionButton) -> Self {
        self.item(Item::More(Box::new(button)))
    }

    /// A button with a text (`ActionUtil.SHOW_TEXT_IN_TOOLBAR`), as wide as it needs.
    pub fn text_button(self, button: ActionButtonWithText, window: &Window, cx: &App) -> Self {
        let (width, height) = button.preferred_size(window, cx);
        self.item(Item::Text(size(width, height), Box::new(button)))
    }

    /// A component of its own, `width` wide (`CustomComponentAction.createCustomComponent`), made
    /// again for the popup of the whole toolbar.
    pub fn custom(self, width: f32, render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.item(Item::Custom(width, None, std::rc::Rc::new(render)))
    }

    /// The same with its height, for a toolbar that is as high as its items.
    pub fn custom_sized(self, size: Size<f32>, render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.item(Item::Custom(size.width, Some(size.height), std::rc::Rc::new(render)))
    }

    /// A check box (`CheckboxAction`, `ThreeStateCheckboxAction`): `check_box` makes one with this text.
    pub fn check_box(
        self,
        text: impl Into<SharedString>,
        window: &Window,
        cx: &App,
        check_box: impl Fn(SharedString, &mut Window, &mut App) -> CheckBox + 'static,
    ) -> Self {
        let text = text.into();
        let room = check_box_size(&text, window, cx);
        self.custom_sized(room, move |window, cx| in_toolbar(room, check_box(text.clone(), window, cx)))
    }

    /// `ActionToolbarImpl.MySeparator`.
    pub fn separator(self) -> Self {
        self.item(Item::Separator(None))
    }

    /// A separator with the name of what comes after it (`setShowSeparatorTitles`), which a vertical toolbar and the popup leave out.
    pub fn titled_separator(self, title: impl Into<SharedString>, window: &Window, cx: &App) -> Self {
        let (title, theme) = (title.into(), cx.theme());
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = crate::text_metrics::integer_string_width(&title, &font, separator_font_size(theme), window);
        self.item(Item::Separator(Some((title, width.into()))))
    }

    /// The items added after this stand at the toolbar's end (`RightAlignedToolbarAction`). For the first item it changes nothing.
    pub fn at_the_end(mut self) -> Self {
        self.at_end = true;
        self
    }

    /// The rest of the buttons at the right end, as a second toolbar with insets of its own (`TreeActionsToolbarPanel`).
    pub fn spacer(self) -> Self {
        self.item(Item::Spacer)
    }
}

impl RenderOnce for ActionToolbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            cx.on_release(|state: &mut ToolbarState, cx| state.close(cx)).detach();
            ToolbarState::default()
        });
        let theme = cx.theme();
        let (placing, buttons, vertical) = (self.placing(theme), self.buttons, self.buttons.vertical);
        let insets = placing.insets;
        let (mut left, mut right) = self.halves();
        if self.in_place {
            left.iter_mut().chain(&mut right).for_each(Entry::set_in_place);
        }
        let has_second = self.has_second();
        // Those without items keep the size of one with buttons.
        let across = match left.is_empty() && right.is_empty() {
            true if vertical => vertical_width(theme),
            true => height(theme),
            false if vertical => self.preferred_size(theme).width,
            false => self.preferred_size(theme).height,
        };
        let lines = placing.layout == ToolbarLayout::Lines;
        let left_slots = slots(&left, buttons);
        let measured = left_slots.clone();
        let content = crate::size_aware::with_allocation(move |bounds, window, cx| {
            let whole = bounds.size.map(f32::from);
            let right_slots = slots(&right, buttons);
            // The toolbar at the right end keeps its width, this one takes the rest.
            let right_width = if has_second { placing.preferred(&right_slots, whole).width } else { 0. };
            let area = size(whole.width - right_width, whole.height);
            let places = placing.place(&left_slots, area);
            let visible = places.iter().position(Option::is_none).unwrap_or(left.len());
            let overflows = visible < left.len();
            let origin = window.bounds().origin;
            let on_screen = Bounds::new(origin + bounds.origin, area.map(px));
            // The popup's: a horizontal toolbar's holds the whole group, over this one; a vertical
            // toolbar's holds the actions that don't fit, at its left with its bottom on this
            // one's.
            let shown: Vec<Entry> = if vertical { left[visible..].to_vec() } else { left.clone() };
            let popup_size = popup_placing(insets).preferred(&slots(&shown, Buttons::REGULAR), Size::default());
            let popup_size = popup_size.max(&size(MINIMUM_BUTTON_SIZE, MINIMUM_BUTTON_SIZE)).map(px);
            let popup_origin = match vertical {
                true => point(on_screen.left(), on_screen.bottom() - popup_size.height),
                false if ON_THE_RIGHT.get() => point(on_screen.right() - popup_size.width, on_screen.top()),
                false => on_screen.origin,
            };
            // It closes as the toolbar moves, changes size or fits, and as its window is left.
            let gone = state
                .read(cx)
                .popup
                .as_ref()
                .is_some_and(|popup| !overflows || popup.toolbar != on_screen || !crate::popup_window::is_active(window, cx));
            if gone {
                state.update(cx, |state, cx| state.close(cx));
            }
            let popup = state.read(cx).popup.as_ref().map(|popup| popup.view.clone());
            if let Some(view) = &popup {
                let items = shown.clone();
                view.update(cx, |view, cx| {
                    view.items = items;
                    cx.notify();
                });
            }
            let mut render = |items: Vec<Entry>, slots: &[Slot], places: Vec<Option<Bounds<f32>>>| -> Vec<AnyElement> {
                let across = placing.across(slots);
                let placed = items.into_iter().zip(places);
                placed.filter_map(|(item, place)| Some(item.render_at(place?, buttons, across, window, cx))).collect()
            };
            // `calculateAutoPopupRect`: the space past the last item shown.
            let edge =
                visible.checked_sub(1).and_then(|last| places[last]).map_or(0., |last| if vertical { last.bottom() } else { last.right() });
            let mut row = render(left, &left_slots, places);
            let right_places = placing.place(&right_slots, size(right_width, whole.height));
            let right = render(right, &right_slots, right_places);
            if overflows {
                // `paintComponent`: the icon at the end of that space, a pixel in, centered across the toolbar by whole halves; the
                // mouse over the space shows the popup.
                let hover = state.clone();
                let expand: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>> = Default::default();
                let measured = expand.clone();
                let inner = size(area.width - insets.left - insets.right, area.height - insets.top - insets.bottom);
                let space = div().id("toolbar-expand").absolute().flex();
                let space = match vertical {
                    true => space
                        .left(px(insets.left))
                        .top(px(edge))
                        .w(px(inner.width))
                        .h(px((area.height - edge - insets.bottom).max(0.)))
                        .flex_col()
                        .pl(px(crate::text_metrics::centered(inner.width, EXPAND_ICON)))
                        .justify_end()
                        .pb(px(1.)),
                    false => space
                        .right(px(insets.right))
                        .top(px(insets.top))
                        .w(px((area.width - edge - insets.right).max(0.)))
                        .h(px(inner.height))
                        .pt(px(crate::text_metrics::centered(inner.height, EXPAND_ICON)))
                        .justify_end()
                        .pr(px(1.)),
                };
                row.push(
                    space
                        // Where there is less room than its size, it reaches over what is before it.
                        .child(div().flex_none().child(crate::icon(EXPAND_ICON_PATH).size(px(EXPAND_ICON))))
                        .child(gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0())
                        .on_hover(move |hovered, window, cx| {
                            let origin = window.bounds().origin;
                            if *hovered {
                                let expand = expand.get();
                                let expand = Bounds::new(origin + expand.origin, expand.size);
                                show_auto_popup(
                                    &hover,
                                    (shown.clone(), insets),
                                    Bounds::new(popup_origin, popup_size),
                                    on_screen,
                                    expand,
                                    window,
                                    cx,
                                );
                            } else {
                                let pointer = origin + window.mouse_position();
                                hover.update(cx, |state, cx| state.mouse_moved(pointer, cx));
                            }
                        })
                        .into_any_element(),
                );
            }
            let toolbar = |width: f32, items: Vec<AnyElement>| div().h_full().w(px(width)).overflow_hidden().relative().children(items);
            // `BorderLayout`: the toolbar at the right end stands at its edge also where the panel is narrower, and nothing is
            // left for the other then.
            let panel = div()
                .size_full()
                .relative()
                .overflow_hidden()
                .when(area.width > 0., |panel| panel.child(toolbar(area.width, row)))
                .when(!right.is_empty(), |panel| panel.child(toolbar(right_width, right).absolute().top_0().right_0()));
            let moved = state.clone();
            panel.when(popup.is_some(), |panel| {
                // The mouse anywhere else in the window (`setCancelOnMouseOutCallback`).
                panel.child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, _, window, cx| {
                                let pointer = window.bounds().origin + event.position;
                                moved.update(cx, |state, cx| state.mouse_moved(pointer, cx));
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
        });
        let container = div().flex_none();
        match vertical {
            true if lines => container.size_full().min_h_0().child(content),
            true => container.w(px(across)).h_full().min_h_0().child(content),
            false if lines => {
                let height =
                    move |width: Pixels, _: &mut Window, _: &mut App| px(placing.preferred(&measured, size(f32::from(width), 0.)).height);
                container
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(crate::size_aware::height_for_width(height))
                    .child(div().absolute().inset_0().child(content))
            }
            false => container.w_full().min_w_0().h(px(self.height.unwrap_or(across))).child(content),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::SharedString;

    use super::*;

    #[test]
    fn separators_only_stand_between_items() {
        let item = |toolbar: ActionToolbar| toolbar.custom(10., |_, _| div().into_any_element());
        let toolbar = item(ActionToolbar::new("test").separator()).separator().separator();
        let toolbar = item(item(toolbar).separator().spacer().separator()).separator();
        let left: Vec<_> = (0..toolbar.items.len()).filter(|index| !toolbar.is_unnecessary(*index)).collect();
        assert_eq!(left, [1, 3, 4, 6, 8]);
    }

    /// Two buttons, a separator and three more.
    fn five() -> ActionToolbar {
        let button = |toolbar: ActionToolbar, index: usize| toolbar.button(ActionButton::new(("button", index), "expui/general/add.svg"));
        (2..5).fold((0..2).fold(ActionToolbar::new("toolbar"), button).separator(), button)
    }

    /// Where the items are, as they were in the original with insets of 7 and 5.
    fn places(toolbar: ActionToolbar, width: f32, height: f32) -> Vec<Option<(f32, f32, f32, f32)>> {
        let around = Edges { left: 7., right: 7., top: 5., bottom: 5. };
        let (layout, equal, room_for_arrow) = (toolbar.layout, toolbar.equal, toolbar.room_for_arrow);
        let insets = toolbar.insets.unwrap_or(around);
        let placing = Placing { layout, equal, room_for_arrow, insets, buttons: toolbar.buttons };
        let slots = slots(&toolbar.items, toolbar.buttons);
        let height = if height == 0. { placing.preferred(&slots, size(width, height)).height } else { height };
        let places = placing.place(&slots, size(width, height));
        let of = |place: Bounds<f32>| (place.origin.x, place.origin.y, place.size.width, place.size.height);
        places.into_iter().map(|place| place.map(of)).collect()
    }

    #[test]
    fn items_go_where_the_layout_says() {
        let in_order = [(7., 26.), (33., 26.), (59., 7.), (66., 26.), (92., 26.), (118., 26.)].map(|(x, width)| Some((x, 5., width, 24.)));
        assert_eq!(places(five().layout(ToolbarLayout::OneLine), 80., 50.), in_order);
        assert_eq!(places(five(), 220., 34.), in_order);
        // The arrow's room is left free, or not.
        assert_eq!(places(five(), 99., 34.).iter().flatten().count(), 3);
        assert_eq!(places(five().no_room_for_arrow(), 99., 34.).iter().flatten().count(), 4);

        let lines = |width: f32| {
            let places = places(five().layout(ToolbarLayout::Lines), width, 0.);
            places.into_iter().flatten().map(|(x, y, ..)| (x, y)).collect::<Vec<_>>()
        };
        assert_eq!(lines(100.), [(7., 5.), (33., 5.), (59., 5.), (66., 5.), (7., 29.), (33., 29.)]);
        // Wide enough for a third of the buttons, whatever the room is.
        assert_eq!(lines(40.), [(7., 5.), (7., 29.), (33., 29.), (7., 53.), (7., 77.), (7., 101.)]);

        let small = places(five().small(), 107., 24.);
        assert_eq!([small[0], small[2], small[5]], [(0., 3., 20., 18.), (40., 0., 7., 24.), (87., 3., 20., 18.)].map(Some));
        let vertical = places(five().small().vertical(), 24., 107.);
        assert_eq!([vertical[1], vertical[2]], [(3., 20., 18., 20.), (0., 40., 24., 7.)].map(Some));
    }

    #[test]
    fn some_items_stand_at_the_end() {
        let button = || ActionButton::new("last", "expui/general/add.svg");
        let last = |toolbar: ActionToolbar, width: f32| *places(toolbar, width, 0.).last().expect("an item");
        assert_eq!(last(five().more(button()), 220.), Some((191., 6., 22., 22.)));
        assert_eq!(last(five().more(button()), 150.), None);
        assert_eq!(last(five().layout(ToolbarLayout::OneLine).more(button()), 220.), Some((144., 6., 22., 22.)));
        assert_eq!(last(five().at_the_end().button(button()), 220.), Some((187., 5., 26., 24.)));
        // Its own width is taken off each line.
        assert_eq!(last(five().layout(ToolbarLayout::Lines).at_the_end().button(button()), 120.), Some((87., 53., 26., 24.)));
        // Not the first one.
        assert_eq!(last(ActionToolbar::new("toolbar").at_the_end().button(button()), 220.), Some((7., 5., 26., 24.)));
    }

    /// A toolbar of ten buttons in a pane with room for a few.
    struct Pane {
        on_the_right: bool,
    }

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let icon = "expui/general/add.svg";
            let toolbar = (0..10).fold(ActionToolbar::new("toolbar"), |toolbar, index| {
                toolbar.button(ActionButton::new(SharedString::from(format!("add-{index}")), icon))
            });
            div().ml(px(400.)).w(px(100.)).child(in_tool_window(self.on_the_right, toolbar))
        }
    }

    #[gpui::test]
    fn the_popup_of_a_tool_window_on_the_right_ends_with_the_toolbar(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, _| Pane { on_the_right: false });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        for on_the_right in [false, true] {
            view.update(cx, |view, cx| {
                view.on_the_right = on_the_right;
                cx.notify();
            });
            cx.simulate_mouse_move(point(px(10.), px(300.)), None, gpui::Modifiers::default());
            cx.run_until_parked_with_frame();
            // Over the arrow at the end.
            cx.simulate_mouse_move(point(px(490.), px(15.)), None, gpui::Modifiers::default());
            cx.run_until_parked_with_frame();
            let frame = cx.update(|window, _| window.bounds().origin.x);
            let own = cx.update(|window, _| window.window_handle());
            let popups: Vec<_> = cx.windows().into_iter().filter(|window| *window != own).collect();
            let [popup] = popups[..] else { panic!("{} popups", popups.len()) };
            let bounds = cx.update(|_, cx| popup.update(cx, |_, window, _| window.bounds())).expect("the popup");
            let border = cx.update(|_, cx| crate::popup_window::border_inset(crate::popup_window::default_content_border(cx)));
            match on_the_right {
                false => assert_eq!(bounds.left() - frame, px(400. - border)),
                true => assert_eq!(bounds.right() - frame, px(500. + border)),
            }
        }
    }

    /// A toolbar with a second one at its right end, in a pane this wide.
    struct Halves {
        width: f32,
        clicked: Vec<usize>,
    }

    impl Render for Halves {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let button = |index: usize| {
                ActionButton::new(("button", index), "expui/general/add.svg")
                    .on_click(cx.listener(move |this, _, _, _| this.clicked.push(index)))
            };
            let toolbar = ActionToolbar::new("toolbar").button(button(0)).button(button(1)).spacer().button(button(2)).button(button(3));
            div().ml(px(400.)).w(px(self.width)).child(toolbar)
        }
    }

    #[gpui::test]
    fn the_toolbar_at_the_right_end_keeps_its_place(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, _| Halves { width: 0., clicked: Vec::new() });
        let cx = &mut cx;
        let (left, right) = cx.update(|_, cx| (insets(cx.theme()).left, insets(cx.theme()).right));
        let mut click = |width: f32, x: f32| {
            view.update(cx, |view, cx| {
                view.width = width;
                view.clicked.clear();
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            cx.simulate_click(point(px(400. + x), px(15.)), gpui::Modifiers::default());
            view.update(cx, |view, _| view.clicked.clone())
        };
        let half = BUTTON_WIDTH / 2.;
        assert_eq!(click(200., left + half), [0]);
        assert_eq!(click(200., 200. - right - 3. * half), [2]);
        // Too narrow for the one at the right end alone.
        assert_eq!(click(50., 50. - right - half), [3]);
        assert_eq!(click(50., 5.), [2]);
    }
}
