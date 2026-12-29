// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionToolbarImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionUpdater.kt (removeUnnecessarySeparators)
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/ActionToolbar.java (DEFAULT_MINIMUM_BUTTON_SIZE)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Toolbar.horizontalToolbarInsets)

//! A toolbar of action buttons (`ActionToolbarImpl`), horizontal or vertical: its insets, each
//! button in a cell of the minimum button size and its insets, separators between groups, the
//! buttons centered across a toolbar wider than it needs. Laid out as `AutoLayoutStrategy` lays a
//! regular toolbar out: what does not fit hides behind the expand icon at the end, and hovering
//! that shows the whole toolbar in a popup over it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Edges, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, RenderOnce, StatefulInteractiveElement as _, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowOptions, div, point, px,
};

use crate::action_button::ActionButton;
use crate::action_button_with_text::ActionButtonWithText;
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
const SEPARATOR_WIDTH: f32 = 7.;
const SEPARATOR_GAP: f32 = 2.;
const SEPARATOR_CENTER: f32 = 3.;
/// The expand icon (`AllIcons.Ide.Link`, the New UI's chevron), whose room every item but the
/// last leaves.
pub(crate) const EXPAND_ICON: f32 = 16.;
const EXPAND_ICON_PATH: &str = "expui/general/chevronRight.svg";

type CustomItem = std::rc::Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
enum Item {
    Button(Box<ActionButton>),
    /// A button with a text, this wide.
    Text(f32, Box<ActionButtonWithText>),
    /// A component of its own (`CustomComponentAction`), this wide.
    Custom(f32, CustomItem),
    Separator,
    /// The gap before a second toolbar at the panel's right end (`TreeActionsToolbarPanel`).
    Spacer,
}

impl Item {
    /// The item's size along the toolbar.
    fn length(&self) -> f32 {
        match self {
            Item::Button(button) => BUTTON_WIDTH + button.arrow_width(),
            Item::Text(width, _) | Item::Custom(width, _) => *width,
            Item::Separator => SEPARATOR_WIDTH,
            Item::Spacer => 0.,
        }
    }

    /// The item in a horizontal toolbar of this `height`: in its middle, by whole pixels (`AutoLayoutStrategy.doCalculateBounds`).
    fn render_in(self, height: f32, window: &mut Window, cx: &mut App) -> AnyElement {
        // The others are as tall as they like.
        let is_own_size = matches!(self, Item::Button(_) | Item::Text(..) | Item::Separator);
        let item = self.render(false, window, cx);
        if !is_own_size {
            return item;
        }
        let top = ((height - BUTTON_HEIGHT) / 2.).floor();
        div().flex_none().self_start().mt(px(top)).child(item).into_any_element()
    }

    fn render(self, vertical: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme();
        let (width, height) = if vertical { (BUTTON_HEIGHT, BUTTON_WIDTH) } else { (BUTTON_WIDTH, BUTTON_HEIGHT) };
        match self {
            Item::Button(button) => div()
                .flex_none()
                .w(px(width + button.arrow_width()))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .child(if vertical { button.vertical() } else { *button })
                .into_any_element(),
            Item::Text(_, button) => button.into_any_element(),
            Item::Custom(width, render) => div().flex_none().w(px(width)).child(render(window, cx)).into_any_element(),
            Item::Separator if vertical => {
                // `MySeparator.paintComponent` across a vertical toolbar: from the gap to the
                // button's width less two gaps, at the center.
                div()
                    .flex_none()
                    .w(px(BUTTON_HEIGHT))
                    .h(px(SEPARATOR_WIDTH))
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .left(px(SEPARATOR_GAP))
                            .top(px(SEPARATOR_CENTER))
                            .w(px(BUTTON_HEIGHT - 2. * SEPARATOR_GAP))
                            .h(px(1.))
                            .bg(crate::current_theme::action_button::separator(theme)),
                    )
                    .into_any_element()
            }
            Item::Separator => crate::toolbar_separator_sized(px(BUTTON_HEIGHT), theme).into_any_element(),
            // The right toolbar's own left inset and the left one's right inset meet here.
            Item::Spacer => div().flex_1().into_any_element(),
        }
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
    (items, insets_x): (Vec<Item>, (f32, f32)),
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
    let view = cx.new(|_| PopupToolbar { items, insets_x, state: state.downgrade(), owner: owner_window, owner_origin });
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
    items: Vec<Item>,
    /// The insets of its toolbar's border at the left and the right (`setBorder(myParent.border)`).
    insets_x: (f32, f32),
    state: gpui::WeakEntity<ToolbarState>,
    owner: AnyWindowHandle,
    owner_origin: Point<Pixels>,
}

impl Render for PopupToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shift = window.bounds().origin - self.owner_origin;
        let height = f32::from(window.viewport_size().height);
        let items: Vec<AnyElement> = self
            .items
            .iter()
            .cloned()
            .map(|item| match item {
                Item::Button(button) => Item::Button(Box::new(button.for_owner(self.owner, shift))),
                Item::Text(width, button) => Item::Text(width, Box::new(button.for_owner(self.owner, shift))),
                item => item,
            })
            .map(|item| item.render_in(height, window, cx))
            .collect();
        let background = cx.theme().color_or("Panel.background", 0x191A1C);
        let content = div()
            .id("toolbar-popup")
            .size_full()
            .pl(px(self.insets_x.0))
            .pr(px(self.insets_x.1))
            .flex()
            .items_center()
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

#[derive(IntoElement)]
pub struct ActionToolbar {
    id: ElementId,
    items: Vec<Item>,
    /// The height it is laid out at, when not its preferred one.
    height: Option<f32>,
    vertical: bool,
    /// The left and right insets, where the owner sets the toolbar's border.
    insets_x: Option<(f32, f32)>,
}

impl ActionToolbar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), items: Vec::new(), height: None, vertical: false, insets_x: None }
    }

    /// A horizontal toolbar whose owner sets its border (`component.border`), in place of the
    /// toolbar insets: `left` and `right` across it, none along.
    pub fn insets_x(mut self, left: f32, right: f32) -> Self {
        self.insets_x = Some((left, right));
        self
    }

    /// The width the items take with the insets, laid out in full.
    pub fn preferred_width(&self, theme: &Theme) -> f32 {
        let insets = insets(theme);
        let (left, right) = self.insets_x.unwrap_or((insets.left, insets.right));
        let toolbars = if self.items.iter().any(|item| matches!(item, Item::Spacer)) { 2. } else { 1. };
        let length = |index: usize| if self.is_unnecessary(index) { 0. } else { self.items[index].length() };
        toolbars * (left + right) + (0..self.items.len()).map(length).sum::<f32>()
    }

    /// The least width the toolbar is laid out at (`AutoLayoutStrategy.calcMinimumSize`): the expand icon in the insets, or
    /// nothing without items.
    pub fn minimum_width(&self, theme: &Theme) -> f32 {
        let insets = insets(theme);
        let (left, right) = self.insets_x.unwrap_or((insets.left, insets.right));
        if self.items.is_empty() { 0. } else { left + EXPAND_ICON_SIZE + right }
    }

    /// Whether an item is a separator with nothing before it, or nothing but another one after it, in its toolbar
    /// (`ActionUpdater.removeUnnecessarySeparators`).
    fn is_unnecessary(&self, index: usize) -> bool {
        let is_end = |item: Option<&Item>| item.is_none_or(|item| matches!(item, Item::Spacer));
        let is_separator = |item: &&Item| matches!(item, Item::Separator);
        let next = self.items.get(index + 1);
        let before = self.items[..index].iter().rev().find(|item| !is_separator(item));
        is_separator(&&self.items[index]) && (is_end(next) || next.is_some_and(|next| is_separator(&next)) || is_end(before))
    }

    /// A vertical toolbar (`SwingConstants.VERTICAL`), as tall as its panel.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// The height the toolbar is laid out at, when its panel makes it taller than it needs, or lower.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// A button, in its cell.
    pub fn button(mut self, button: ActionButton) -> Self {
        self.items.push(Item::Button(Box::new(button)));
        self
    }

    /// A button with a text (`ActionUtil.SHOW_TEXT_IN_TOOLBAR`), as wide as it needs.
    pub fn text_button(mut self, button: ActionButtonWithText, window: &Window, cx: &App) -> Self {
        self.items.push(Item::Text(button.preferred_size(window, cx).0, Box::new(button)));
        self
    }

    /// A component of its own, `width` wide (`CustomComponentAction.createCustomComponent`), made
    /// again for the popup of the whole toolbar.
    pub fn custom(mut self, width: f32, render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.items.push(Item::Custom(width, std::rc::Rc::new(render)));
        self
    }

    /// `ActionToolbarImpl.MySeparator`.
    pub fn separator(mut self) -> Self {
        self.items.push(Item::Separator);
        self
    }

    /// The rest of the buttons at the right end, as a second toolbar with insets of its own (`TreeActionsToolbarPanel`).
    pub fn spacer(mut self) -> Self {
        self.items.push(Item::Spacer);
        self
    }

    /// `AutoLayoutStrategy.doCalculateBounds` for the items before the spacer, in `length` along
    /// the toolbar: how many show, each but the last leaving room for the expand icon.
    fn visible_count(items: &[Item], length: f32) -> usize {
        let mut x = 0.;
        for (index, item) in items.iter().enumerate() {
            let last = index + 1 == items.len();
            let room = if last { 0. } else { EXPAND_ICON };
            if x + item.length() + room > length {
                return index;
            }
            x += item.length();
        }
        items.len()
    }
}

impl RenderOnce for ActionToolbar {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut kept = (0..self.items.len()).map(|index| !self.is_unnecessary(index)).collect::<Vec<_>>().into_iter();
        self.items.retain(|_| kept.next().unwrap_or(true));
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            cx.on_release(|state: &mut ToolbarState, cx| state.close(cx)).detach();
            ToolbarState::default()
        });
        let vertical = self.vertical;
        let container = div().flex_none();
        let theme = cx.theme();
        let (popup_insets, popup_height) = (insets(theme), height(theme));
        let own_insets = if vertical { vertical_insets(theme) } else { popup_insets };
        let height = self.height.unwrap_or(popup_height);
        let container =
            if vertical { container.w(px(vertical_width(theme))).h_full().min_h_0() } else { container.w_full().min_w_0().h(px(height)) };
        container.child(crate::size_aware::with_allocation(move |bounds, window, cx| {
            let split = self.items.iter().position(|item| matches!(item, Item::Spacer)).unwrap_or(self.items.len());
            let (left, right) = self.items.split_at(split);
            let (inset_left, inset_right) = self.insets_x.unwrap_or((own_insets.left, own_insets.right));
            let insets = inset_left + inset_right;
            // The toolbar at the right end keeps its width, this one takes the rest.
            let right_width = if right.is_empty() { 0. } else { right.iter().map(Item::length).sum::<f32>() + insets };
            let length = if vertical {
                f32::from(bounds.size.height) - own_insets.top - own_insets.bottom
            } else {
                f32::from(bounds.size.width) - right_width - insets
            };
            let visible = Self::visible_count(left, length);
            let overflows = visible < left.len();
            let origin = window.bounds().origin;
            let on_screen = Bounds::new(origin + bounds.origin, gpui::size(bounds.size.width - px(right_width), bounds.size.height));
            // The popup's: a horizontal toolbar's holds the whole group, over this one; a vertical
            // toolbar's holds the actions that don't fit, at its left with its bottom on this
            // one's.
            let shown: Vec<Item> = if vertical { left[visible..].to_vec() } else { left.to_vec() };
            let popup_insets_x = if vertical { (popup_insets.left, popup_insets.right) } else { (inset_left, inset_right) };
            let popup_width = shown.iter().map(Item::length).sum::<f32>() + popup_insets_x.0 + popup_insets_x.1;
            let popup_size = gpui::size(px(popup_width), px(if vertical { popup_height } else { height }));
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
            // `AutoLayoutStrategy`: without the height for its insets, the buttons still start below the upper one.
            let is_low = !vertical && self.insets_x.is_none() && height < popup_height;
            let render = |item: Item, window: &mut Window, cx: &mut App| match vertical {
                true => item.render(true, window, cx),
                false => item.render_in(if is_low { BUTTON_HEIGHT } else { height }, window, cx),
            };
            let mut row: Vec<AnyElement> = left[..visible].iter().cloned().map(|item| render(item, window, cx)).collect();
            if overflows {
                // `paintComponent`: the icon at the end of the space past the last item shown, a
                // pixel in, centered across the toolbar by whole halves; the mouse over that space shows the popup.
                let hover = state.clone();
                let expand: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>> = Default::default();
                let measured = expand.clone();
                let space = div().id("toolbar-expand").flex_1().min_w_0().min_h_0().flex();
                let space = if vertical {
                    space.w(px(BUTTON_HEIGHT)).flex_col().items_center().justify_end().pb(px(1.))
                } else {
                    let across = height - own_insets.top - own_insets.bottom;
                    space.h(px(across)).pt(px(crate::text_metrics::centered(across, EXPAND_ICON))).justify_end().pr(px(1.))
                };
                row.push(
                    space
                        // Where there is less room than its size, it reaches over what is before it.
                        .child(div().flex_none().child(crate::icon(EXPAND_ICON_PATH).size(px(EXPAND_ICON))))
                        .relative()
                        .child(gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0())
                        .on_hover(move |hovered, window, cx| {
                            let origin = window.bounds().origin;
                            if *hovered {
                                let expand = expand.get();
                                let expand = Bounds::new(origin + expand.origin, expand.size);
                                show_auto_popup(
                                    &hover,
                                    (shown.clone(), popup_insets_x),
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
            let toolbar = |width: Pixels, items: Vec<AnyElement>| {
                let toolbar = div().h_full().w(width).overflow_hidden().pl(px(inset_left)).pr(px(inset_right)).flex().items_center();
                toolbar
                    .when(is_low, |toolbar| toolbar.items_start().pt(px(own_insets.top)))
                    .when(vertical, |toolbar| toolbar.pt(px(own_insets.top)).pb(px(own_insets.bottom)).flex_col())
                    .children(items)
            };
            // `BorderLayout`: the toolbar at the right end stands at its edge also where the panel is narrower, and nothing is
            // left for the other then.
            let left_width = bounds.size.width - px(right_width);
            let right: Vec<AnyElement> = right.iter().skip(1).cloned().map(|item| render(item, window, cx)).collect();
            let panel = div()
                .size_full()
                .relative()
                .overflow_hidden()
                .when(left_width > px(0.), |panel| panel.child(toolbar(left_width, row)))
                .when(!right.is_empty(), |panel| panel.child(toolbar(px(right_width), right).absolute().top_0().right_0()));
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
        }))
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
