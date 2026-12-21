// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionToolbarImpl.kt
// - platform/platform-api/src/com/intellij/openapi/actionSystem/ActionToolbar.java (DEFAULT_MINIMUM_BUTTON_SIZE)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Toolbar.horizontalToolbarInsets)

//! A toolbar of action buttons (`ActionToolbarImpl`), horizontal or vertical: its insets, each
//! button in a cell of the minimum button size and its insets, separators between groups, the
//! buttons centered across a toolbar wider than it needs. Laid out as `AutoLayoutStrategy` lays a
//! regular toolbar out: what does not fit hides behind the expand icon at the end, and hovering
//! that shows the whole toolbar in a popup over it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, StatefulInteractiveElement as _, Styled,
    Window, anchored, deferred, div, px,
};

use crate::ActiveTheme;
use crate::action_button::ActionButton;

/// `ToolBar.horizontalToolbarInsets` and `verticalToolbarInsets` in the New UI.
pub const INSET_X: f32 = 7.;
pub const INSET_Y: f32 = 5.;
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
pub const MINIMUM_HEIGHT: f32 = if EXPAND_ICON_SIZE > MINIMUM_BUTTON_SIZE { EXPAND_ICON_SIZE } else { MINIMUM_BUTTON_SIZE } + 2. * INSET_Y;
/// A vertical toolbar's preferred width.
pub const VERTICAL_WIDTH: f32 = BUTTON_HEIGHT + 2. * INSET_X;
/// The toolbar's preferred height.
pub const HEIGHT: f32 = BUTTON_HEIGHT + 2. * INSET_Y;
/// `MySeparator`'s preferred width (its length along the toolbar), and where its line goes: a gap
/// in from the button's edges, at the center of the width.
const SEPARATOR_WIDTH: f32 = 7.;
const SEPARATOR_GAP: f32 = 2.;
const SEPARATOR_CENTER: f32 = 3.;
/// The expand icon (`AllIcons.Ide.Link`, the New UI's chevron), whose room every item but the
/// last leaves.
const EXPAND_ICON: f32 = 16.;
const EXPAND_ICON_PATH: &str = "expui/general/chevronRight.svg";

type CustomItem = std::rc::Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
enum Item {
    Button(Box<ActionButton>),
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
            Item::Button(_) => BUTTON_WIDTH,
            Item::Custom(width, _) => *width,
            Item::Separator => SEPARATOR_WIDTH,
            Item::Spacer => 0.,
        }
    }

    fn render(self, vertical: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme();
        let (width, height) = if vertical { (BUTTON_HEIGHT, BUTTON_WIDTH) } else { (BUTTON_WIDTH, BUTTON_HEIGHT) };
        match self {
            Item::Button(button) => {
                div().flex_none().w(px(width)).h(px(height)).flex().items_center().justify_center().child(*button).into_any_element()
            }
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

/// Whether the overflow popup is open and hovered.
#[derive(Default)]
struct ToolbarState {
    popup: bool,
    /// The mouse is over the expand icon's space (`myAutoPopupRec`), or over the popup.
    over_expand: bool,
    over_popup: bool,
}

impl ToolbarState {
    /// The popup closes once the mouse is over neither it nor the expand icon's space
    /// (`setCancelOnMouseOutCallback`). Checked after the frame, as the popup taking the mouse
    /// from the space below it reaches both in turn.
    fn close_unless_over(state: &gpui::Entity<ToolbarState>, cx: &mut App) {
        let state = state.clone();
        cx.defer(move |cx| {
            state.update(cx, |state, cx| {
                if state.popup && !state.over_expand && !state.over_popup {
                    state.popup = false;
                    cx.notify();
                }
            });
        });
    }
}

#[derive(IntoElement)]
pub struct ActionToolbar {
    id: ElementId,
    items: Vec<Item>,
    height: f32,
    vertical: bool,
    /// The left and right insets, where the owner sets the toolbar's border.
    insets_x: Option<(f32, f32)>,
}

impl ActionToolbar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), items: Vec::new(), height: HEIGHT, vertical: false, insets_x: None }
    }

    /// A horizontal toolbar whose owner sets its border (`component.border`), in place of the
    /// toolbar insets: `left` and `right` across it, none along.
    pub fn insets_x(mut self, left: f32, right: f32) -> Self {
        self.insets_x = Some((left, right));
        self
    }

    /// The width the items take with the insets, laid out in full.
    pub fn preferred_width(&self) -> f32 {
        let (left, right) = self.insets_x.unwrap_or((INSET_X, INSET_X));
        left + right + self.items.iter().map(Item::length).sum::<f32>()
    }

    /// A vertical toolbar (`SwingConstants.VERTICAL`), as tall as its panel.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// The height the toolbar is laid out at, when its panel makes it taller than it needs.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A button, in its cell.
    pub fn button(mut self, button: ActionButton) -> Self {
        self.items.push(Item::Button(Box::new(button)));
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

    /// The rest of the buttons at the right end, as a second toolbar there.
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| ToolbarState::default());
        let vertical = self.vertical;
        let container = div().flex_none();
        let container =
            if vertical { container.w(px(VERTICAL_WIDTH)).h_full().min_h_0() } else { container.w_full().min_w_0().h(px(self.height)) };
        container.child(crate::size_aware::with_allocation(move |bounds, window, cx| {
            let split = self.items.iter().position(|item| matches!(item, Item::Spacer)).unwrap_or(self.items.len());
            let (left, right) = self.items.split_at(split);
            let right_length: f32 = right.iter().map(Item::length).sum();
            let (inset_left, inset_right) = self.insets_x.unwrap_or((INSET_X, INSET_X));
            let length = if vertical {
                f32::from(bounds.size.height) - 2. * INSET_Y
            } else {
                f32::from(bounds.size.width) - inset_left - inset_right
            };
            let visible = Self::visible_count(left, length - right_length);
            let overflows = visible < left.len();
            let popup = overflows && state.read(cx).popup;
            let mut row: Vec<AnyElement> = left[..visible].iter().cloned().map(|item| item.render(vertical, window, cx)).collect();
            if overflows {
                // `paintComponent`: the icon at the end of the space past the last item shown, a
                // pixel in, centered across the toolbar; the mouse over that space shows the popup.
                let hover = state.clone();
                let space = div().id("toolbar-expand").flex_1().flex();
                let space = if vertical {
                    space.w(px(BUTTON_HEIGHT)).flex_col().items_center().justify_end().pb(px(1.))
                } else {
                    space.h(px(BUTTON_HEIGHT)).items_center().justify_end().pr(px(1.))
                };
                row.push(
                    space
                        .child(crate::icon(EXPAND_ICON_PATH).size(px(EXPAND_ICON)))
                        .on_hover(move |hovered, _, cx| {
                            hover.update(cx, |state, cx| {
                                state.over_expand = *hovered;
                                state.popup |= *hovered;
                                cx.notify();
                            });
                            if !*hovered {
                                ToolbarState::close_unless_over(&hover, cx);
                            }
                        })
                        .into_any_element(),
                );
            }
            let right: Vec<AnyElement> = right.iter().cloned().map(|item| item.render(vertical, window, cx)).collect();
            row.extend(right);
            let toolbar = div().size_full().relative().overflow_hidden().pl(px(inset_left)).pr(px(inset_right)).flex().items_center();
            toolbar.when(vertical, |d| d.py(px(INSET_Y)).flex_col()).children(row).when(popup, |toolbar| {
                // `ActionToolbarImpl.showAutoPopup`: a horizontal `PopupToolbar` laid out without
                // hiding anything, with this toolbar's border and background. A horizontal
                // toolbar's holds the whole group, over this one; a vertical toolbar's holds the
                // actions that don't fit, at its left with its bottom on this one's. It closes as
                // the mouse leaves both it and the expand icon's space, or an action runs.
                // The window's border lies within its bounds, over the toolbar's border.
                let (frame, border) = crate::popup_menu::popup_frame(cx.theme().color_or("Panel.background", 0x191A1C), cx);
                let close = state.clone();
                let leave = state.clone();
                let shown: Vec<Item> = if vertical {
                    left[visible..].to_vec()
                } else {
                    self.items.iter().filter(|item| !matches!(item, Item::Spacer)).cloned().collect()
                };
                let items: Vec<AnyElement> = shown.into_iter().map(|item| item.render(false, window, cx)).collect();
                let frame = frame.id("toolbar-popup").px(px(INSET_X - border)).flex().items_center();
                let frame = if vertical { frame.py(px(INSET_Y - border)) } else { frame.h(px(self.height)) };
                let placed = if vertical {
                    anchored().anchor(gpui::Anchor::BottomLeft).position(bounds.bottom_left())
                } else {
                    anchored().position(bounds.origin)
                };
                toolbar.child(
                    deferred(
                        placed.child(
                            frame
                                .children(items)
                                .on_hover(move |hovered, _, cx| {
                                    leave.update(cx, |state, cx| {
                                        state.over_popup = *hovered;
                                        cx.notify();
                                    });
                                    if !*hovered {
                                        ToolbarState::close_unless_over(&leave, cx);
                                    }
                                })
                                .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
                                    close.update(cx, |state, cx| {
                                        state.popup = false;
                                        cx.notify();
                                    });
                                }),
                        ),
                    )
                    .with_priority(1),
                )
            })
        }))
    }
}
