// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowToolbar.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ResizeStripeManager.kt
// - platform/platform-impl/src/com/intellij/toolWindow/MoreSquareStripeButton.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/AbstractDroppableStripe.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/SquareStripeButton.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/SquareStripeButtonLook.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/StripeButtonSeparator.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerNotifications.kt

//! The tool window bars (stripes) at the frame's sides: the tool windows' buttons, with or without their names, the More button,
//! and the bars' width.

use gpui::{AnyElement, Edges, Hsla, linear_color_stop, linear_gradient, point, size};
use jolt_ui::FontMetrics;
use jolt_ui::current_theme::tool_window::stripe;
use jolt_ui::help_tooltip::Alignment;
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::tool_window_balloon::{BalloonPlace, BalloonPosition, BalloonTarget};

use super::stripe_drag::{LEFT_COLUMN, RIGHT_COLUMN, SEPARATOR_HEIGHT};
use super::*;

/// The stripe bounds' key for the More button.
pub(super) const MORE_TOOL_WINDOWS: &str = "<more tool windows>";
/// `ToolWindowShowNamesAction`.
pub(crate) const SHOW_NAMES: &str = "ToolWindowShowNamesAction";
/// The key of the More button's side among a project's properties (`ToolWindowManagerState.moreButton`).
const MORE_SIDE_KEY: &str = "moreToolWindowsSide";

/// `SquareStripeButtonLookHorizontalText.iconLabelGap`.
const ICON_LABEL_GAP: f32 = 3.;
/// The width of the end of a cut off name that fades out (`paintIcon`'s `gradientWidth`).
const FADE_WIDTH: f32 = 3.;
/// `ide.splitter.mouseZone`: how close to the bar's edge a press starts to resize it.
const MOUSE_ZONE: f32 = 6.;

/// Whether a tool window's button is on the left bar.
pub(super) fn is_on_left_bar(tool: &ToolWindowInfo) -> bool {
    tool.anchor == Anchor::Left || tool.anchor == Anchor::Bottom && !tool.split
}

/// The sizes of a bar's buttons.
#[derive(Clone, Copy)]
pub(super) struct BarMetrics {
    left: bool,
    names: bool,
    /// The width of its buttons. The bar has a line beside them, toward the content.
    pub width: Pixels,
    /// The height of a button without its name.
    height: Pixels,
    /// Around a button's background (`SquareStripeButtonLook.getIconPadding`).
    padding: Edges<Pixels>,
}

impl BarMetrics {
    /// A button inside its padding, of all it takes in the bar.
    pub fn area(&self, button: gpui::Size<Pixels>) -> gpui::Size<Pixels> {
        size(button.width - self.padding.left - self.padding.right, button.height - self.padding.top - self.padding.bottom)
    }

    /// Where a button's [`Self::area`] starts in it.
    pub fn area_origin(&self) -> gpui::Point<Pixels> {
        point(self.padding.left, self.padding.top)
    }

    /// All that the button of the tool window `name` takes (`SquareStripeButtonLookHorizontalText.getPreferredSize`).
    pub fn button(&self, name: &str, cx: &App) -> gpui::Size<Pixels> {
        let label = if self.names { ICON_LABEL_GAP + (name_metrics(cx).height * name_lines(name)) as f32 } else { 0. };
        size(self.width, self.height + px(label))
    }

    /// The More button never has a name.
    fn more(&self) -> gpui::Size<Pixels> {
        size(self.width, self.height)
    }

    fn cell(&self, button: gpui::Size<Pixels>) -> Div {
        let padding = self.padding;
        div().w(button.width).h(button.height).flex_none().pt(padding.top).pl(padding.left).pb(padding.bottom).pr(padding.right)
    }

    /// The slot a dropped button `height` high would take (`AbstractDroppableStripe.paintComponent`):
    /// `ToolWindow.Button.DragAndDrop.buttonDropBackground` inside the icon padding, rounded as the buttons are.
    fn slot(&self, height: Pixels, theme: &Theme) -> Div {
        let background = theme.color_or("ToolWindow.Button.DragAndDrop.buttonDropBackground", 0x35538F);
        self.cell(size(self.width, height)).relative().child(div().size_full().rounded(stripe::button_radius(theme)).bg(background))
    }

    /// `StripeButtonSeparator`, between a stripe's buttons and those of its split half: 11 pixels high, with a 24 pixel line at
    /// half its height, centered between the buttons' icon paddings. One that a drop added has a color of its own (`dndState`,
    /// `stripeSeparatorColor`).
    fn separator(&self, drop_added: bool, theme: &Theme) -> Div {
        const LINE_WIDTH: f32 = 24.;
        let area = f32::from(self.width - self.padding.left - self.padding.right);
        let x = f32::from(self.padding.left) + ((area - LINE_WIDTH) / 2.).trunc();
        div().w(self.width).h(px(SEPARATOR_HEIGHT)).flex_none().relative().child(
            div().absolute().left(px(x)).top(px((SEPARATOR_HEIGHT / 2.).floor())).w(px(LINE_WIDTH)).h(px(1.)).bg(if drop_added {
                theme.color_or("ToolWindow.Stripe.DragAndDrop.separatorColor", 0x548AF7)
            } else {
                stripe::separator(theme)
            }),
        )
    }
}

/// What a side's stripe shows from its top down.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StripeItem {
    Button(&'static str),
    /// Between the buttons of the two halves; `drop` where the drop shows an empty half.
    Separator {
        drop: bool,
    },
    /// Where the dropped button would go, in a half that is empty or not.
    Slot {
        empty_half: bool,
    },
    /// The empty half, while the drop goes to the other one.
    EmptyHalf,
}

/// `AbstractDroppableStripe.getButtonsToLayOut` and `recomputeBounds` for the stripe of a side: `first` and `split` are the buttons
/// of its halves without the dragged one, `drop` the half and place that one would take.
fn side_items(first: &[&'static str], split: &[&'static str], drop: Option<(bool, usize)>) -> Vec<StripeItem> {
    let one_empty = first.is_empty() != split.is_empty();
    let half = |buttons: &[&'static str], is_split: bool| {
        let mut items: Vec<StripeItem> = buttons.iter().map(|id| StripeItem::Button(id)).collect();
        match drop {
            Some((to_split, slot)) if to_split == is_split => {
                items.insert(slot.min(items.len()), StripeItem::Slot { empty_half: one_empty && buttons.is_empty() })
            }
            Some(_) if one_empty && buttons.is_empty() => items.push(StripeItem::EmptyHalf),
            _ => {}
        }
        items
    };
    let mut items = half(first, false);
    if !first.is_empty() && !split.is_empty() || one_empty && drop.is_some() {
        items.push(StripeItem::Separator { drop: one_empty });
    }
    items.extend(half(split, true));
    items
}

/// The half and place in the stripe of a side for a button dropped `y` below the stripe's top (`recomputeBounds`): before the first
/// button whose middle is below the pointer. The halves are given by the heights of their buttons, without the dragged one.
pub(super) fn side_slot(y: f32, first: &[f32], split: &[f32], dragged: f32) -> (bool, usize) {
    let before = |y: f32, height: f32| y < (height / 2.).floor();
    if first.is_empty() && split.is_empty() {
        return (false, 0);
    }
    // `separatorTopSide`: the room of the empty first half.
    let mut top = if first.is_empty() { dragged } else { 0. };
    for (index, height) in first.iter().enumerate() {
        if before(y - top, *height) {
            return (false, index);
        }
        top += height;
    }
    if before(y - top, SEPARATOR_HEIGHT) {
        return (false, first.len());
    }
    top += SEPARATOR_HEIGHT;
    for (index, height) in split.iter().enumerate() {
        if before(y - top, *height) {
            return (true, index);
        }
        top += height;
    }
    (true, split.len())
}

/// `getTextFont`: `RelativeFont.TINY` of the button's.
fn name_font_size(theme: &Theme) -> Pixels {
    jolt_ui::fonts::relative_size(theme.ui_font_size, -2)
}

fn name_metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, name_font_size(theme), gpui::FontWeight::NORMAL, cx)
}

/// `getStripeSplitTextLineCount`.
fn name_lines(name: &str) -> i32 {
    if name.trim().contains(' ') { 2 } else { 1 }
}

/// `getStripeSplitText`: a name of several words in the two lines whose widths differ least.
fn split_name(name: &str, width: impl Fn(&str) -> i32) -> Vec<String> {
    let words: Vec<&str> = name.trim().split(' ').collect();
    if words.len() <= 2 {
        return words.into_iter().map(str::to_owned).collect();
    }
    let split = |index: usize| [words[..index].join(" "), words[index..].join(" ")];
    let lines = (1..words.len()).map(split).min_by_key(|[left, right]| (width(left) - width(right)).abs());
    lines.expect("several words").into()
}

/// What a button's background shows, by which its name fades out (`SquareStripeButtonLookExtension.getBackgroundColor`).
#[derive(Clone, Copy)]
struct NameColors {
    text: Hsla,
    /// The background, and while the mouse is over the button.
    background: Hsla,
    hovered: Hsla,
}

impl NameColors {
    fn new(active: bool, visible: bool, theme: &Theme) -> Self {
        let bar = stripe::background(theme);
        // A translucent black or white isn't what shows, which is computed. Another translucent color is taken as it is.
        let shown = |color: Hsla| {
            let is_extreme = color.l == 0. || color.l == 1.;
            if is_extreme && color.a < 1. { bar.blend(color) } else { color }
        };
        let hovered = shown(stripe::button_hover_background(theme));
        let (background, hovered) = if active {
            (shown(stripe::button_selected_background(theme)), None)
        } else if visible {
            (shown(stripe::button_pushed_background(theme)), None)
        } else {
            (bar, Some(hovered))
        };
        // `StripeButtonUi.FOREGROUND_COLOR`.
        let text = if active {
            stripe::button_selected_foreground(theme)
        } else {
            theme.color_or("ToolWindow.Button.foreground", if theme.is_dark() { 0x9DA0A8 } else { 0x5A5D6B })
        };
        Self { text, background, hovered: hovered.unwrap_or(background) }
    }
}

/// `SquareStripeButtonLookHorizontalText.paintIcon`'s gradient, from 40% of a color to all of it.
fn fade(color: Hsla) -> gpui::Background {
    linear_gradient(90., linear_color_stop(color.alpha(0.4), 0.), linear_color_stop(color, 1.))
}

impl Workbench {
    /// The sizes of the left or right bar's buttons, wider with the names (`ResizeStripeManager.createLayout`).
    pub(super) fn bar_metrics(&self, left: bool, cx: &App) -> BarMetrics {
        let theme = cx.theme();
        let options = frame_options::options(cx);
        let names = options.tool_window_names;
        let button = stripe::button_size(theme);
        // `hasButtons`: a bar with just the More button isn't wider.
        let has_buttons = self.tool_windows.iter().any(|tool| tool.on_stripe && self.available(tool) && is_on_left_bar(tool) == left);
        let width = if names && has_buttons {
            let width = if left { options.left_bar_width } else { options.right_bar_width };
            // The bar's border is in its width.
            px((bar_width(width as i32, theme) - 1) as f32)
        } else {
            button.width
        };
        BarMetrics { left, names, width, height: button.height, padding: stripe::icon_padding(theme, left, names) }
    }

    /// The sizes of the bar a tool window's button is on, and what the button takes there.
    pub(super) fn button_metrics(&self, tool: &ToolWindowInfo, cx: &App) -> (BarMetrics, gpui::Size<Pixels>) {
        let metrics = self.bar_metrics(is_on_left_bar(tool), cx);
        let button = metrics.button(&tool.title, cx);
        (metrics, button)
    }

    /// The heights of the buttons `ids`.
    pub(super) fn button_heights(&self, ids: &[&'static str], cx: &App) -> Vec<f32> {
        let height = |id: &&'static str| {
            let tool = self.tool_windows.iter().find(|tool| tool.id == *id)?;
            Some(f32::from(self.button_metrics(tool, cx).1.height))
        };
        ids.iter().filter_map(height).collect()
    }

    pub(super) fn render_stripe(&self, side: Anchor, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let left = side == Anchor::Left;
        let metrics = self.bar_metrics(left, cx);
        // The left bar also holds the bottom tool windows; the split bottom ones go right.
        let bottom_split = !left;
        // The dragged tool window leaves its stripe while it moves (`startDrag`).
        let drag = self.stripe_drag.as_ref();
        let dragged = drag.map(|drag| drag.id);
        let target = drag.and_then(|drag| drag.target);
        let height = drag.map_or(metrics.height, |drag| drag.button.height);
        let drop = target.filter(|target| target.anchor == side).map(|target| (target.split, target.slot));
        let items = side_items(&self.stripe_group(side, false, dragged), &self.stripe_group(side, true, dragged), drop);
        let mut bottom: Vec<StripeItem> =
            self.stripe_group(Anchor::Bottom, bottom_split, dragged).into_iter().map(StripeItem::Button).collect();
        if let Some(target) = target.filter(|target| target.anchor == Anchor::Bottom && target.split == bottom_split) {
            bottom.insert(target.slot.min(bottom.len()), StripeItem::Slot { empty_half: false });
        }
        let element = |item: StripeItem| -> Option<AnyElement> {
            Some(match item {
                StripeItem::Button(id) => {
                    let tool = self.tool_windows.iter().find(|tool| tool.id == id)?;
                    // Marked as unported while its tool window has no content.
                    let button = self.stripe_button(tool, &metrics, window, cx);
                    jolt_ui::unported::wrap(button, !crate::tool_window::has_content(id))
                }
                StripeItem::Separator { drop } => metrics.separator(drop, theme).into_any_element(),
                StripeItem::Slot { empty_half } => {
                    let mark = empty_half.then(|| stripe_drag::empty_half(size(metrics.width, height), theme).absolute().top_0().left_0());
                    metrics.slot(height, theme).children(mark).into_any_element()
                }
                StripeItem::EmptyHalf => stripe_drag::empty_half(size(metrics.width, height), theme).into_any_element(),
            })
        };

        let columns = self.stripe_bounds.clone();
        let column_id = if left { LEFT_COLUMN } else { RIGHT_COLUMN };
        div()
            // The stripe's border toward the content: 1px, transparent in Islands; the right
            // stripe's is at its left (`ToolWindowRightToolbar`'s `customLineLeft`).
            .w(metrics.width + px(1.))
            .when(!left, |d| d.pl(px(1.)))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .opacity(self.frame_opacity(window, cx))
            .when(!theme.is_islands(), |d| d.bg(stripe::background(theme)))
            // `ResizeStripeManager`'s `PopupHandler`.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    let choose = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                        choose_frame_option(&id, cx);
                    };
                    ContextMenu::show(this, |this| &mut this.context_menu, vec![show_names_entry(cx)], event.position, choose, window, cx);
                    ContextMenu::keep_for_toggles(this, |this| &mut this.context_menu, |_, _, cx| vec![show_names_entry(cx)], window, cx);
                }),
            )
            // `ToolWindowToolbar`'s top wrapper: a line along its top in the main toolbar's border
            // color (transparent in Islands) over the top buttons.
            .child(div().w(metrics.width).h(px(1.)).flex_none().bg(main_toolbar_theme::border_color(theme)))
            .children(items.into_iter().filter_map(element).collect::<Vec<_>>())
            .children(self.has_more_button(side).then(|| self.render_more_button(&metrics, window, cx)))
            .relative()
            // The column's bounds, for the drop zones (`StripeV2.containsPoint`).
            .child(
                gpui::canvas(move |bounds, _, _| _ = columns.borrow_mut().insert(column_id, bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(div().flex_1())
            // The bottom group stacks up from the bottom: its visual order is the reverse of its own.
            .children(bottom.into_iter().filter_map(element).collect::<Vec<_>>())
            .children(metrics.names.then(|| self.bar_handle(side, cx)))
    }

    /// The edge of a bar that resizes it (`ResizeStripeManager.mySplitter`), whose zone ends with the bar (`noDeepestComponent`).
    fn bar_handle(&self, side: Anchor, cx: &Context<Self>) -> impl IntoElement + use<> {
        let left = side == Anchor::Left;
        let workbench = cx.weak_entity();
        div()
            .id(if left { "resize-left-bar" } else { "resize-right-bar" })
            .absolute()
            .top_0()
            .h_full()
            .w(px(MOUSE_ZONE))
            .when(left, |handle| handle.right_0())
            .when(!left, |handle| handle.left_0())
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                    // The button below isn't pressed.
                    cx.stop_propagation();
                    this.bar_drag_offset = None;
                }),
            )
            // The width is counted from the first move, which gpui may not take for a drag yet.
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) && this.bar_drag_offset.is_none() {
                    this.drag_bar(side, event.position.x, window, cx);
                }
            }))
            .on_drag(docked_areas::DraggedDivider::Bar(side), move |_, _, window, cx| {
                workbench
                    .update(cx, |this, cx| {
                        if this.bar_drag_offset.is_none() {
                            this.drag_bar(side, window.mouse_position().x, window, cx);
                        }
                    })
                    .ok();
                cx.new(|_| docked_areas::DividerDrag)
            })
    }

    /// `ResizeStripeManager.setProportion`: the bar's edge follows the mouse from where it was at the first move.
    pub(super) fn drag_bar(&mut self, side: Anchor, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let mut options = frame_options::options(cx);
        let current = if side == Anchor::Left { &mut options.left_bar_width } else { &mut options.right_bar_width };
        let frame = f32::from(window.viewport_size().width);
        let start = (frame * (f32::from(x) / frame).clamp(0., 1.)) as i32;
        let width = if side == Anchor::Left { start } else { frame as i32 - start };
        let offset = *self.bar_drag_offset.get_or_insert(*current as i32 - width);
        let width = bar_width(width + offset, cx.theme()) as u32;
        if *current != width {
            *current = width;
            cx.set_global(options);
            jolt_settings::save(cx);
            cx.refresh_windows();
        }
    }

    /// Notes each tool window's stripe for balloons, and forgets where the buttons that don't show were.
    pub(super) fn update_stripe_buttons(&self, cx: &App) {
        let (left, right) = (self.shows_stripe(Anchor::Left, cx), self.shows_stripe(Anchor::Right, cx));
        let bar_shows = |on_left: bool| if on_left { left } else { right };
        let shows = |id: &str| match id {
            LEFT_COLUMN => left,
            RIGHT_COLUMN => right,
            MORE_TOOL_WINDOWS => self.has_more_button(self.more_side()) && bar_shows(self.more_side() == Anchor::Left),
            _ => {
                let tool = self.tool_windows.iter().find(|tool| tool.id == id);
                tool.is_some_and(|tool| tool.on_stripe && self.available(tool) && bar_shows(is_on_left_bar(tool)))
            }
        };
        self.stripe_bounds.borrow_mut().retain(|id, _| shows(id));
        *self.stripe_buttons.borrow_mut() = self
            .tool_windows
            .iter()
            .map(|tool| (tool.id, super::StripeButton { anchor: tool.anchor, on_stripe: tool.on_stripe && self.available(tool) }))
            .collect();
    }

    /// `MoreSquareStripeButton.isAvailable`: on its side, while some tool window has no stripe button.
    pub(super) fn has_more_button(&self, side: Anchor) -> bool {
        self.more_side() == side && self.tool_windows.iter().any(|tool| !tool.on_stripe)
    }

    /// `ToolWindowManagerImpl.getMoreButtonSide`.
    fn more_side(&self) -> Anchor {
        let right = jolt_settings::ProjectProperties::get(&self.root, MORE_SIDE_KEY).is_some_and(|side| side == "right");
        if right { Anchor::Right } else { Anchor::Left }
    }

    /// `ShowMoreToolWindowsAction`'s button.
    fn render_more_button(&self, metrics: &BarMetrics, window: &Window, cx: &Context<Self>) -> AnyElement {
        const CELL: &str = "stripe-more-cell";
        let theme = cx.theme();
        let bounds = self.stripe_bounds.clone();
        // `MoreSquareStripeButton.updateToolTipText`: beside the button, at once.
        let help =
            HelpTooltip::new(ActionTexts::message("messages.UIBundle", "tool.window.new.stripe.more.title", &[], cx).unwrap_or_default())
                .location(if metrics.left { Alignment::Right } else { Alignment::Left })
                .initial_delay(std::time::Duration::ZERO)
                .hide_delay(std::time::Duration::ZERO);
        let other = if metrics.left { Anchor::Right } else { Anchor::Left };
        let icon = bar_icon(general::MORE_HORIZONTAL_20, theme);
        let drag_icon = icon.clone();
        let (workbench, origin, area) = (cx.weak_entity(), metrics.area_origin(), metrics.area(metrics.more()));
        let cell = metrics
            .cell(metrics.more())
            .id(CELL)
            .relative()
            // `setDragState`: its room stays while it is dragged.
            .when(self.more_drag.is_some(), |cell| cell.invisible())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| this.stripe_press = Some(event.position)),
            )
            .when(jolt_ui::UiSettings::may_drag(window, cx), |cell| {
                cell.on_drag(stripe_drag::MoreDrag, move |_, offset, window, cx| {
                    let grab = workbench
                        .update(cx, |this, cx| {
                            this.more_button_dragged(window.mouse_position().x, window, cx);
                            let cell = this.stripe_bounds.borrow().get(MORE_TOOL_WINDOWS).copied();
                            this.stripe_press.zip(cell).map(|(press, cell)| press - cell.origin)
                        })
                        .ok()
                        .flatten()
                        .unwrap_or(offset);
                    stripe_drag::StripeDragImage::start(drag_icon.clone(), area, grab - origin, offset, window, cx)
                })
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let side = if other == Anchor::Left { "Left" } else { "Right" };
                    let text = ActionTexts::message("messages.UIBundle", "tool.window.more.button.move", &[side], cx).unwrap_or_default();
                    let entries = vec![MenuEntry::Item(MenuItem::new("MoveMoreButton", text))];
                    let choose =
                        move |this: &mut Self, _: SharedString, _: &mut Window, cx: &mut Context<Self>| this.move_more_button(other, cx);
                    ContextMenu::show(this, |this| &mut this.context_menu, entries, event.position, choose, window, cx);
                }),
            )
            .child(
                gpui::canvas(move |cell, _, _| _ = bounds.borrow_mut().insert(MORE_TOOL_WINDOWS, cell), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(
                ActionButton::new("stripe-more", icon)
                    .draggable()
                    .area(area)
                    .icon_size(stripe::icon_size(theme))
                    .radius(stripe::button_radius(theme))
                    .hover_background(stripe::button_hover_background(theme))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.show_more_tool_windows(window, cx))),
            );
        help.wrap(cell, CELL).into_any_element()
    }

    /// `ToolWindowManagerImpl.setMoreButtonSide`.
    /// `relocate` and `processDragFinish` for the More button: it goes to the half of the frame it is over.
    pub(super) fn more_button_dragged(&mut self, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let side = if x > (window.viewport_size().width / 2.).floor() { Anchor::Right } else { Anchor::Left };
        if self.more_drag != Some(side) {
            self.more_drag = Some(side);
            cx.notify();
        }
    }

    pub(super) fn more_button_dropped(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.more_drag.take() {
            if side != self.more_side() {
                self.move_more_button(side, cx);
            }
            cx.notify();
        }
    }

    fn move_more_button(&mut self, side: Anchor, cx: &mut Context<Self>) {
        let side = if side == Anchor::Right { "right" } else { "left" };
        jolt_settings::ProjectProperties::set(&self.root, MORE_SIDE_KEY, side.into());
        cx.notify();
    }

    /// `ShowMoreToolWindowsAction`: the tool windows without a stripe button
    /// (`ToolWindowsGroup.getToolWindowActions` skipping those shown), by their ⌘ digit and then
    /// their id, at least 300 wide, at the bar's edge level with the More button.
    /// Choosing one shows it, which puts its button on its stripe.
    fn show_more_tool_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, PopupWindow};
        const MIN_POPUP_WIDTH: f32 = 300.;
        let Some(button) = self.stripe_bounds.borrow().get(MORE_TOOL_WINDOWS).copied() else { return };
        let mut windows: Vec<(&'static str, SharedString, SharedString, Option<SharedString>)> = self
            .tool_windows
            .iter()
            .filter(|tw| !tw.on_stripe && self.has_window(tw, cx))
            .map(|tw| (tw.id, tw.title.clone(), tw.small_icon(), ActionShortcuts::text(&window_actions::activate_action(tw.id), cx)))
            .collect();
        // `comparingMnemonic`: the ⌘ digit's, then the id ignoring case.
        windows.sort_by_cached_key(|(id, ..)| {
            (window_actions::tool_window_digit(&window_actions::activate_action(id), cx), id.to_lowercase())
        });
        let entries = windows
            .into_iter()
            .map(|(id, title, icon, shortcut)| ListEntry::Item(ListItem { icon: Some(icon), shortcut, ..ListItem::new(id, title) }))
            .collect();
        // `showPopup`: from the bar's edge, a pixel past its buttons.
        let x = if self.more_side() == Anchor::Left { button.right() + px(1.) } else { button.left() - px(1. + MIN_POPUP_WIDTH) };
        let origin = window.bounds().origin + point(x, button.top());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let popup = PopupWindow::open(
            None,
            entries,
            ListStyle { min_width: MIN_POPUP_WIDTH, ..Default::default() },
            origin,
            window,
            move |id, cx| {
                cx.update_window(handle, |_, window, cx| {
                    workbench
                        .update(cx, |this, cx| {
                            if let Some(tw) = this.tool_windows.iter_mut().find(|tw| tw.id == id.as_ref()) {
                                tw.on_stripe = true;
                                let id = tw.id;
                                this.show_tool_window(id, window, cx);
                            }
                        })
                        .ok();
                })
                .ok();
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// A tool window's button (`SquareStripeButtonLook`): selected while the tool window is active, pushed while it is visible
    /// without focus.
    fn stripe_button(&self, tw: &ToolWindowInfo, metrics: &BarMetrics, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = tw.id;
        let active = tw.visible && self.is_active(id, window, cx);
        let bounds = self.stripe_bounds.clone();
        let (workbench, icon) = (cx.weak_entity(), bar_icon(tw.icon, theme));
        let drag_icon = icon.clone();
        let size = metrics.button(&tw.title, cx);
        // `SquareStripeButton.updateToolTipText`: the title and the activation action's shortcut
        // (`ActivateToolWindowAction.getActionIdForToolWindow`), beside the button (the whole
        // cell) on the stripe's inner side, shown and hidden at once.
        let help = HelpTooltip::new(tw.title.clone())
            .shortcut(ActionShortcuts::text(&window_actions::activate_action(id), cx))
            .location(if metrics.left { Alignment::Right } else { Alignment::Left })
            .initial_delay(std::time::Duration::ZERO)
            .hide_delay(std::time::Duration::ZERO);
        let cell_id = SharedString::from(format!("drag-{id}"));
        let (origin, area) = (metrics.area_origin(), metrics.area(size));
        let mut button = ActionButton::new(SharedString::from(format!("stripe-{id}")), icon)
            .draggable()
            // `ProblemsViewIconUpdater`: a badge while there are errors in the project.
            .badge((id == layout::PROBLEMS && self.problems_view.read(cx).count(crate::problems_view::Tab::ProjectErrors) > 0).then(|| {
                // `JBUI.CurrentTheme.IconBadge.ERROR`.
                theme.color_or("IconBadge.errorBackground", if theme.is_dark() { 0xDB5C5C } else { 0xE55765 })
            }))
            .area(area)
            .icon_size(stripe::icon_size(theme))
            .radius(stripe::button_radius(theme))
            .hover_background(stripe::button_hover_background(theme))
            .selected(active, stripe::button_selected_background(theme), stripe::button_selected_foreground(theme))
            .pushed(tw.visible, stripe::button_pushed_background(theme), stripe::button_pushed_border(theme))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.stripe_button_clicked(id, window, cx)));
        if metrics.names {
            // `SquareStripeButtonLookHorizontalText.paintIcon` places the icon as without the name.
            let icon_area = metrics.area(metrics.more()).height;
            button = button.label(icon_area, name_label(&tw.title, NameColors::new(active, tw.visible, theme), metrics, window, cx));
        }
        let cell = metrics
            .cell(size)
            .id(cell_id.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| this.stripe_press = Some(event.position)),
            )
            // `ToolWindowDragHelper.startDrag`: the button's image where the button was, the point
            // pressed under the pointer. gpui starts the drag a few pixels on, from where it is then.
            .when(jolt_ui::UiSettings::may_drag(window, cx), |cell| {
                cell.on_drag(docking::ToolDrag(id), move |_, offset, window, cx| {
                    let grab = workbench
                        .update(cx, |this, cx| {
                            let cell = this.stripe_bounds.borrow().get(id).copied();
                            let grab = match (this.stripe_press, cell) {
                                (Some(press), Some(cell)) => press - cell.origin,
                                _ => offset,
                            };
                            this.start_stripe_drag(id, grab, cx);
                            grab
                        })
                        .unwrap_or(offset);
                    // `initialOffset`: from the image, which is the button inside its icon padding.
                    stripe_drag::StripeDragImage::start(drag_icon.clone(), area, grab - origin, offset, window, cx)
                })
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.tool_options(id, ToolMenu::Stripe, event.position, window, cx)
                }),
            )
            .relative()
            // Where the button is, for the balloons that point at it.
            .child(
                gpui::canvas(
                    move |cell, _, _| {
                        bounds.borrow_mut().insert(id, cell);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(button);
        help.wrap(cell, cell_id)
    }
}

/// `notifySquareButtonByBalloon` and `findBallonAlignment`: where the balloon of the tool window `id` shows: half its button's height
/// down, or More's when it has none.
pub(super) fn balloon_target(id: &'static str, bounds: &super::StripeBounds, buttons: &super::StripeButtons) -> BalloonTarget {
    let (bounds, buttons) = (bounds.clone(), buttons.clone());
    std::rc::Rc::new(move |window, cx| {
        let bounds = bounds.borrow();
        let middle = |button: &gpui::Bounds<Pixels>| button.top() + px((f32::from(button.size.height) as i32 / 2) as f32);
        if let Some(button) = bounds.get(id) {
            // It asks for the side toward the frame's edge, where the balloon doesn't fit.
            let on_right = bounds.get(RIGHT_COLUMN).is_some_and(|bar| button.left() >= bar.left());
            let (x, position) =
                if on_right { (button.left(), BalloonPosition::AtRight) } else { (button.right(), BalloonPosition::AtLeft) };
            return Some(BalloonPlace { point: point(x, middle(button)), position: Some(position) });
        }
        if let Some(more) = bounds.get(MORE_TOOL_WINDOWS) {
            return Some(BalloonPlace { point: point(more.right(), middle(more)), position: Some(BalloonPosition::AtLeft) });
        }
        // `createPositionTracker` for the tool windows' pane, without a pointer. Without bars the pane is a gap away from the frame's
        // sides, which IntelliJ counts twice.
        let (top, gap) = (view_modes::shown_header_height(window, cx), frame_options::empty_gap(cx));
        let border = jolt_ui::window_header::border_width(window, cx);
        let frame = window.viewport_size().map(|side| side - border * 2.);
        let pane = size(frame.width - gap * 2., frame.height - top - status_bar_height(cx));
        let (middle_x, middle_y) = (((pane.width - px(1.)) / 2.).floor(), ((pane.height - px(1.)) / 2.).floor());
        let at = match buttons.borrow().get(id)?.anchor {
            Anchor::Bottom => point(middle_x, pane.height - px(3.)),
            Anchor::Left => point(px(0.), middle_y),
            Anchor::Right => point(pane.width, middle_y),
        };
        Some(BalloonPlace { point: point(at.x + gap * 2. + border, at.y + top + border), position: None })
    })
}

/// `SquareStripeButton.scaleIcon`: a 20 pixel icon as the bars show it.
pub(super) fn bar_icon(icon: &'static str, theme: &Theme) -> SharedString {
    jolt_ui::icon_of_size(icon, f32::from(stripe::icon_size(theme)) as i32)
}

/// `ToolWindowShowNamesAction` in the bars' menus.
pub(super) fn show_names_entry(cx: &App) -> MenuEntry {
    let icon = if frame_options::options(cx).tool_window_names { MenuIcon::Checked } else { MenuIcon::Unchecked };
    MenuEntry::Item(MenuItem { icon, ..MenuItem::new(SHOW_NAMES, ActionTexts::text(SHOW_NAMES, None, cx).unwrap_or_default()) })
}

/// `ResizeStripeManager.checkMinMax`.
fn bar_width(width: i32, theme: &Theme) -> i32 {
    width.clamp(if theme.is_compact() { 33 } else { 40 }, 100)
}

/// A button's name under its icon (`SquareStripeButtonLookHorizontalText.paintIcon`): each line centered in the button, one too
/// long cut off with its end fading out.
fn name_label(
    name: &str,
    colors: NameColors,
    metrics: &BarMetrics,
    window: &Window,
    cx: &App,
) -> impl Fn(SharedString) -> AnyElement + 'static {
    let theme = cx.theme();
    let (family, font_size, font_metrics) = (&theme.ui_font_family, name_font_size(theme), name_metrics(cx));
    let padding = if theme.is_compact() { 4. } else { 6. };
    let origin = metrics.area_origin();
    let icon_size = stripe::icon_size(theme);
    let icon_area = metrics.area(metrics.more()).height;
    let left = px(padding + stripe::text_offset(theme, metrics.left)) - origin.x;
    let top = ((icon_area - icon_size) / 2.).floor() + icon_size + px(ICON_LABEL_GAP);
    let width = f32::from(metrics.width) - 2. * padding;
    // `UIUtil.computeStringWidth` by the button's font metrics, which are integer, and `drawCenteredString` by the painter's.
    let ui_font = jolt_ui::fonts::ui_font(family);
    let button_width = |text: &str| f32::from(jolt_ui::text_metrics::integer_string_width(text, &ui_font, font_size, window));
    let font = jolt_ui::fonts::painter_font(family);
    let height = font_metrics.height;
    let (text_top, line_height) = font_metrics.whole_line(height / 2 + font_metrics.ascent * 2 / 5);
    let lines: Vec<(SharedString, f32, bool)> = split_name(name, |text| button_width(text) as i32)
        .into_iter()
        .map(|line| {
            let painted = f32::from(jolt_ui::text_metrics::painter_string_width(&line, &font, font_size, window)) - 1.;
            let x = ((width - painted) / 2.).trunc().max(0.);
            let is_cut = button_width(&line) > width;
            (line.into(), x, is_cut)
        })
        .collect();
    move |group| {
        let line = |(index, (text, x, is_cut)): (usize, &(SharedString, f32, bool))| {
            let faded_end = || {
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(FADE_WIDTH))
                    .h_full()
                    .bg(fade(colors.background))
                    .group_hover(group.clone(), move |style| style.bg(fade(colors.hovered)))
            };
            div()
                .absolute()
                .left_0()
                .top(px(index as f32 * height as f32))
                .w_full()
                .h(px(height as f32))
                .overflow_hidden()
                .child(div().absolute().left(px(*x)).top(text_top).line_height(line_height).whitespace_nowrap().child(text.clone()))
                .children(is_cut.then(faded_end))
        };
        div()
            .absolute()
            .left(left)
            .top(top)
            .w(px(width))
            .h(px((lines.len() as i32 * height) as f32))
            .font(font.clone())
            .text_size(font_size)
            .text_color(colors.text)
            .children(lines.iter().enumerate().map(line).collect::<Vec<_>>())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::StripeItem::*;
    use super::*;

    #[test]
    fn a_separator_divides_two_halves() {
        assert_eq!(side_items(&["a"], &["b"], None), [Button("a"), Separator { drop: false }, Button("b")]);
        assert_eq!(side_items(&["a"], &[], None), [Button("a")]);
        // One at the top divides nothing.
        assert_eq!(side_items(&[], &["b"], None), [Button("b")]);
    }

    #[test]
    fn a_drop_shows_the_empty_half() {
        let separator = Separator { drop: true };
        assert_eq!(side_items(&["a"], &[], Some((false, 0))), [Slot { empty_half: false }, Button("a"), separator, EmptyHalf]);
        assert_eq!(side_items(&["a"], &[], Some((true, 0))), [Button("a"), separator, Slot { empty_half: true }]);
        assert_eq!(side_items(&[], &["b"], Some((true, 1))), [EmptyHalf, separator, Button("b"), Slot { empty_half: false }]);
        assert_eq!(side_items(&[], &[], Some((false, 0))), [Slot { empty_half: false }]);
        assert_eq!(
            side_items(&["a"], &["b"], Some((true, 0))),
            [Button("a"), Separator { drop: false }, Slot { empty_half: false }, Button("b")]
        );
    }

    #[test]
    fn a_drop_goes_before_the_button_whose_middle_is_below() {
        let (one, two): (&[f32], &[f32]) = (&[40.], &[57., 40.]);
        assert_eq!(side_slot(19., one, two, 40.), (false, 0));
        assert_eq!(side_slot(20., one, two, 40.), (false, 1));
        assert_eq!(side_slot(44., one, two, 40.), (false, 1));
        assert_eq!(side_slot(45., one, two, 40.), (true, 0));
        assert_eq!(side_slot(51. + 28., one, two, 40.), (true, 1));
        assert_eq!(side_slot(500., one, two, 40.), (true, 2));
        // The empty first half has room for the button.
        assert_eq!(side_slot(44., &[], one, 40.), (false, 0));
        assert_eq!(side_slot(45., &[], one, 40.), (true, 0));
        assert_eq!(side_slot(500., &[], &[], 40.), (false, 0));
    }

    #[test]
    fn a_name_takes_the_two_most_even_lines() {
        let width = |text: &str| text.len() as i32;
        assert_eq!(split_name("Git", width), ["Git"]);
        assert_eq!(split_name("Pull Requests", width), ["Pull", "Requests"]);
        assert_eq!(split_name("Problems of the File", width), ["Problems", "of the File"]);
    }
}
