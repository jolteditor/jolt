// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionButton.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/SplitButtonAction.java

//! An icon-only toolbar button. Until the action system is ported it takes a click handler
//! directly instead of an `AnAction`.

use gpui::{
    App, ClickEvent, ElementId, FocusHandle, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::current_theme::action_button;
use crate::press::{PopState, action_press};
use crate::{ActiveTheme, icon};

/// A component opening a popup underneath itself needs its laid-out bounds, even
/// when opened from a keyboard. Record these without changing its preferred size.
pub fn with_bounds(element: gpui::Div, click: impl Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static) -> gpui::Div {
    with_bounds_and_press(element, click).0
}

/// [`with_bounds`], and what a key does to click it.
pub fn with_bounds_and_press(
    element: gpui::Div,
    click: impl Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> (gpui::Div, std::rc::Rc<dyn Fn(&mut Window, &mut App)>) {
    let (element, bounds) = capture_bounds(element);
    let area = bounds.clone();
    let press: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |window, cx| click(&bounds.get(), window, cx));
    let pressed = press.clone();
    let element = crate::popup_window::opens_popup(element).on_mouse_up(MouseButton::Left, move |_, window, cx| {
        if crate::popup_window::takes_press(area.get(), window) {
            pressed(window, cx);
        }
    });
    (element, press)
}

/// A combo opens on press (ContentComboLabel.handleMouseClick).
pub fn on_press_with_bounds(element: gpui::Div, press: impl Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static) -> gpui::Div {
    let (element, bounds) = capture_bounds(element);
    crate::popup_window::opens_popup(element).on_mouse_down(MouseButton::Left, move |event, window, cx| {
        cx.stop_propagation();
        // `UIUtil.isActionClick`.
        if !crate::press::is_close_press(event) {
            press(&bounds.get(), window, cx)
        }
    })
}

pub(crate) fn capture_bounds(element: gpui::Div) -> (gpui::Div, std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>) {
    let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let painted = bounds.clone();
    let element = element
        .relative()
        .child(gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
    (element, bounds)
}

/// How large an icon is drawn, which its badge makes larger.
fn drawn_size(size: Pixels, badge: Option<Hsla>, cx: &App) -> gpui::Size<Pixels> {
    let size = gpui::size(size, size);
    if badge.is_some() { crate::icon::badged_size(size, cx) } else { size }
}

/// The live indicator's color (`JBUI.CurrentTheme.IconBadge.SUCCESS`).
pub fn live_indicator(theme: &crate::Theme) -> Hsla {
    theme.color_or("IconBadge.successBackground", if theme.is_dark() { 0x5FAD65 } else { 0x55A76A })
}

/// `JBUI.CurrentTheme.IconBadge.WARNING`.
pub fn warning_badge(theme: &crate::Theme) -> Hsla {
    theme.color_or("IconBadge.warningBackground", if theme.is_dark() { 0xF2C55C } else { 0xFFAF0F })
}

pub(crate) type ClickHandler = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type LabelBuilder = std::rc::Rc<dyn Fn(SharedString) -> gpui::AnyElement>;
pub(crate) type BoundsHandler = std::rc::Rc<dyn Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static>;
pub(crate) type HoverHandler = std::rc::Rc<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// Goes in a button to tell `handler` of the mouse: a tooltip has the button's own listener.
pub(crate) fn hover_area(handler: HoverHandler) -> impl IntoElement {
    div().id("hover").absolute().inset_0().on_hover(move |inside, window, cx| handler(inside, window, cx))
}

/// `handler` run in the window `owner`, for a button in another one.
pub(crate) fn click_handler_for(owner: gpui::AnyWindowHandle, handler: ClickHandler) -> ClickHandler {
    std::rc::Rc::new(move |event, _, cx| {
        let (handler, event) = (handler.clone(), event.clone());
        cx.defer(move |cx| _ = owner.update(cx, |_, window, cx| handler(&event, window, cx)));
    })
}

/// The same, with bounds in `owner`, from whose origin the button's window is `shift`.
pub(crate) fn bounds_handler_for(owner: gpui::AnyWindowHandle, shift: gpui::Point<Pixels>, handler: BoundsHandler) -> BoundsHandler {
    std::rc::Rc::new(move |bounds, _, cx| {
        let (handler, bounds) = (handler.clone(), gpui::Bounds::new(bounds.origin + shift, bounds.size));
        cx.defer(move |cx| _ = owner.update(cx, |_, window, cx| handler(&bounds, window, cx)));
    })
}

#[derive(IntoElement, Clone)]
pub struct ActionButton {
    /// Shown with the unported mark (`unported`): it doesn't work yet.
    unported: bool,
    help: Option<crate::help_tooltip::HelpTooltip>,
    /// The action the button presents, and the place it presents it at, for its tooltip.
    action: Option<(SharedString, Option<&'static str>)>,
    /// See [`Self::performs`].
    performs: Option<SharedString>,
    id: ElementId,
    icon: SharedString,
    /// The icon while the mouse is over the button (`Presentation.setHoveredIcon`).
    hovered_icon: Option<SharedString>,
    focus: Option<FocusHandle>,
    focus_ring: bool,
    icon_size: Pixels,
    size: Option<Pixels>,
    area: Option<gpui::Size<Pixels>>,
    /// The height the icon is centered in, from the button's top, where a label is below it.
    icon_area: Option<Pixels>,
    label: Option<LabelBuilder>,
    radius: Option<Pixels>,
    hover_background: Option<Hsla>,
    pressed_background: Option<Hsla>,
    selected: Option<(Hsla, Option<Hsla>)>,
    /// A selected button's backgrounds while hovered and pressed, where its look has them.
    selected_states: Option<(Hsla, Hsla)>,
    pushed: Option<(Hsla, Hsla)>,
    disabled: bool,
    stroke: Option<Hsla>,
    dark: bool,
    badge: Option<Hsla>,
    /// The drop-down mark's place from the icon's corner.
    dropdown: Option<f32>,
    /// The press reaches the parent, which drags the button (`MouseDragHelper.setComponentDraggable`).
    draggable: bool,
    on_click: Option<ClickHandler>,
    /// A click that opens a popup underneath the button, given the button's bounds.
    on_click_bounds: Option<BoundsHandler>,
    on_hover: Option<HoverHandler>,
    /// What a press on the arrow of a split button does, given where a menu opens under.
    split: Option<BoundsHandler>,
    /// Its room in a toolbar.
    cell: Cell,
}

/// A button's room in a toolbar (`ActionButton.getPreferredSize`, `ActionToolbarImpl.ActionButtonBorder`): its size with the insets,
/// and those at each side and above and below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cell {
    pub size: gpui::Size<f32>,
    pub inset_x: f32,
    pub inset_y: f32,
}

impl Default for Cell {
    fn default() -> Self {
        use crate::action_toolbar::{BUTTON_HEIGHT, BUTTON_INSET_X, BUTTON_INSET_Y, BUTTON_WIDTH};
        Self { size: gpui::size(BUTTON_WIDTH, BUTTON_HEIGHT), inset_x: BUTTON_INSET_X, inset_y: BUTTON_INSET_Y }
    }
}

/// `ARROW_DOWN` of a split button.
const SPLIT_ARROW: gpui::Size<f32> = gpui::Size { width: 8., height: 4. };
/// The room beside the arrow, and the part of it after the arrow.
const SPLIT_ARROW_GAPS: f32 = 7.;
const AFTER_SPLIT_ARROW: f32 = 3.;

impl ActionButton {
    /// Lets the press reach the parent, so that it can drag the button, as stripe buttons are
    /// dragged (`MouseDragHelper.setComponentDraggable`).
    pub fn draggable(mut self) -> Self {
        self.draggable = true;
        self
    }

    /// A button that isn't a square, its icon in the middle in whole pixels (`IconLook.getIconPosition`).
    pub fn area(mut self, area: gpui::Size<Pixels>) -> Self {
        self.area = Some(area);
        self
    }

    /// Something below the icon, over the button's background, given the button's group for what changes with the mouse. The icon
    /// is centered in the button's first `icon_area` pixels.
    pub fn label(mut self, icon_area: Pixels, label: impl Fn(SharedString) -> gpui::AnyElement + 'static) -> Self {
        self.icon_area = Some(icon_area);
        self.label = Some(std::rc::Rc::new(label));
        self
    }

    /// Marks the control as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    pub fn new(id: impl Into<ElementId>, icon: impl Into<SharedString>) -> Self {
        Self {
            draggable: false,
            unported: false,
            help: None,
            action: None,
            performs: None,
            id: id.into(),
            icon: icon.into(),
            hovered_icon: None,
            focus: None,
            focus_ring: false,
            icon_size: px(16.),
            size: None,
            area: None,
            icon_area: None,
            label: None,
            radius: None,
            hover_background: None,
            pressed_background: None,
            selected: None,
            selected_states: None,
            pushed: None,
            disabled: false,
            stroke: None,
            dark: false,
            badge: None,
            dropdown: None,
            on_click: None,
            on_click_bounds: None,
            on_hover: None,
            split: None,
            cell: Cell::default(),
        }
    }

    /// The action the button presents at `place` (`ActionPlaces`): its tooltip is the action's
    /// text there and its first keyboard shortcut (`ActionButton.updateToolTipText`).
    pub fn action(mut self, id: impl Into<SharedString>, place: Option<&'static str>) -> Self {
        self.action = Some((id.into(), place));
        self
    }

    /// The id of the action that a button with a tooltip of its own performs, for those who listen to actions
    /// (`AnActionListener`).
    pub fn performs(mut self, id: impl Into<SharedString>) -> Self {
        self.performs = Some(id.into());
        self
    }

    /// A help tooltip set up beyond its title: a shortcut, an alignment, delays.
    pub fn help(mut self, help: crate::help_tooltip::HelpTooltip) -> Self {
        self.help = Some(help);
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.help = Some(crate::help_tooltip::HelpTooltip::new(text));
        self
    }
    pub fn hovered_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.hovered_icon = Some(icon.into());
        self
    }

    /// A button that takes the focus from Tab, though not from a press, and shows it (`setFocusable`,
    /// `FieldInplaceActionButtonLook.paintBorder`). Space presses it.
    pub fn focusable(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Shows the focus as a ring at its edges, as the main toolbar's buttons do (`HeaderToolbarButtonLook.paintLookBorder`).
    pub fn focus_ring(mut self) -> Self {
        self.focus_ring = true;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    /// The square size of the button. Defaults to the toolbar button size of the theme.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    pub fn hover_background(mut self, color: Hsla) -> Self {
        self.hover_background = Some(color);
        self
    }

    pub fn pressed_background(mut self, color: Hsla) -> Self {
        self.pressed_background = Some(color);
        self
    }

    /// Shows the button as selected: a `background` fill, with the icon stroked in `foreground`
    /// where there is one. A toolbar's toggle keeps its icon's colors.
    pub fn selected(mut self, selected: bool, background: Hsla, foreground: impl Into<Option<Hsla>>) -> Self {
        self.selected = selected.then_some((background, foreground.into()));
        self
    }

    /// A selected button's backgrounds while hovered and while pressed (`FieldInplaceActionButtonLook`
    /// in the New UI: a rollover paints `getStateBackground`'s `SearchOption.selectedHoveredBackground`
    /// or `selectedPressedBackground`).
    pub fn selected_states(mut self, hovered: Hsla, pressed: Hsla) -> Self {
        self.selected_states = Some((hovered, pressed));
        self
    }

    /// Shows the button pushed (a `PUSHED` look): a `background` fill and a `border` line.
    pub fn pushed(mut self, pushed: bool, background: Hsla, border: Hsla) -> Self {
        self.pushed = pushed.then_some((background, border));
        self
    }

    /// Shows the button disabled, with the icon's disabled look, and ignores clicks.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Draws the icon as outlines in `color` (`toStrokeIcon`), as the run widget does.
    pub fn stroke(mut self, color: Hsla) -> Self {
        self.stroke = Some(color);
        self
    }

    /// Shows the icon as in a dark theme, for a dark background in a light one (`IconLoader.getDarkIcon`).
    pub fn dark_icon(mut self, dark: bool) -> Self {
        self.dark = dark;
        self
    }

    /// Shows the icon with the live indicator (`BadgeIconSupplier.getLiveIndicatorIcon`): a green dot.
    pub fn live(mut self, live: bool, cx: &App) -> Self {
        self.badge = live.then(|| live_indicator(cx.theme()));
        self
    }

    /// A dot in this color at the icon's corner (`IconManager.withIconBadge`).
    pub fn badge(mut self, color: Option<Hsla>) -> Self {
        self.badge = color;
        self
    }

    /// Marks the button as opening a popup: a small triangle in the icon's bottom right corner
    /// (`ActionButtonLook.paintDownArrow`, one pixel right of and below the icon).
    pub fn dropdown(mut self, dropdown: bool) -> Self {
        self.dropdown = dropdown.then_some(1.);
        self
    }

    /// The same mark as a layer of the icon itself (`LayeredIcon.ADD_WITH_DROPDOWN`), right over it.
    pub fn dropdown_layer(mut self) -> Self {
        self.dropdown = Some(0.);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    /// Told as the mouse comes over the button and leaves it (`mouseEntered`, `mouseExited`).
    pub fn on_hover(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(std::rc::Rc::new(handler));
        self
    }

    /// The button in another window than its owner's (a toolbar's popup, `shift` from the owner's
    /// origin): its clicks run in the owner's window, with bounds there.
    pub(crate) fn for_owner(mut self, owner: gpui::AnyWindowHandle, shift: gpui::Point<Pixels>) -> Self {
        self.on_click = self.on_click.map(|handler| click_handler_for(owner, handler));
        let shifted = |handler| bounds_handler_for(owner, shift, handler);
        self.on_click_bounds = self.on_click_bounds.map(shifted);
        self.split = self.split.map(shifted);
        self
    }

    /// A button with this room in its toolbar. The arrow of a split one comes on top.
    pub(crate) fn cell(mut self, cell: Cell) -> Self {
        self.cell = cell;
        self
    }

    /// A button without a background, whatever is done to it (`ActionButtonLook.INPLACE_LOOK`).
    pub fn in_place(mut self) -> Self {
        let none = gpui::transparent_black();
        self.hover_background = Some(none);
        self.pressed_background = Some(none);
        self.selected = self.selected.map(|(_, foreground)| (none, foreground));
        self.selected_states = None;
        self.pushed = None;
        self
    }

    pub(crate) fn icon_extent(&self) -> f32 {
        self.icon_size.into()
    }

    /// A click given the button's window bounds, for a popup group's button, whose popup shows
    /// underneath it (`ActionButton.showActionGroupPopup`).
    pub fn on_click_bounds(mut self, handler: impl Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click_bounds = Some(std::rc::Rc::new(handler));
        self
    }
}

impl ActionButton {
    /// A split button (`SplitButtonAction`): the icon acts as the others do, and an arrow after it opens a menu, such as one of
    /// the actions that the button can have. `menu` gets the bounds under which that opens.
    pub fn split(mut self, menu: impl Fn(&gpui::Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.split = Some(std::rc::Rc::new(menu));
        self
    }

    /// How much wider a split button is.
    pub(crate) fn arrow_width(&self) -> f32 {
        if self.split.is_some() { SPLIT_ARROW.width + SPLIT_ARROW_GAPS } else { 0. }
    }

    /// `SplitButton.paintComponent` and `actionPerformed`.
    fn render_split(self, menu: BoundsHandler, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
        use crate::action_toolbar::MINIMUM_BUTTON_SIZE;
        let Cell { size: gpui::Size { width, height }, inset_x, inset_y } = self.cell;
        let arrow_part = SPLIT_ARROW.width + SPLIT_ARROW_GAPS;
        let width = width + arrow_part;
        let (inner_width, inner_height) = (width - 2. * inset_x, height - 2. * inset_y);
        let theme = cx.theme();
        let radius = self.radius.unwrap_or_else(|| action_button::radius(theme));
        let hover = self.hover_background.unwrap_or_else(|| action_button::hover_background(theme));
        let pushed = self.pressed_background.unwrap_or_else(|| action_button::pressed_background(theme));
        let separator = action_button::hover_separator(theme);
        let group = SharedString::from(format!("action-button-{}", self.id));
        let help = self.help.or_else(|| {
            let (id, place) = self.action.as_ref()?;
            crate::popup_menu::ActionTexts::text(id, *place, cx)?;
            Some(crate::help_tooltip::HelpTooltip::for_action(id, *place, cx))
        });
        let mut button = div().id(self.id.clone()).group(group.clone()).relative().flex_none().w(px(width)).h(px(height));
        button = button.children(self.on_hover.clone().map(hover_area));
        if let Some(help) = help {
            button = help.install_on(button, self.id.clone(), window, cx);
        }
        // Where it is, and whether the arrow was pressed (`mousePressType`).
        let key = ElementId::Name(format!("{}-half", self.id).into());
        let press = window.use_keyed_state(key, cx, |_, _| std::rc::Rc::new(std::cell::Cell::new(false))).read(cx).clone();
        let mut state = PopState::Free;
        if !self.disabled {
            (button, state) = action_press(button, &self.id, window, cx);
        }
        let is_selected = self.selected.is_some();
        let mut look = div().id(SharedString::from(format!("{group}-look"))).absolute().rounded(radius);
        look = look.left(px(inset_x)).top(px(inset_y)).w(px(inner_width)).h(px(inner_height));
        // A part that is pushed, with the corners it has of the whole.
        let split_at = inner_width - arrow_part;
        let half = |arrow: bool| {
            let half = div().absolute().top_0().h_full().bg(pushed);
            match arrow {
                true => half.left(px(split_at)).w(px(arrow_part)).rounded_r(radius),
                false => half.left_0().w(px(split_at)).rounded_l(radius),
            }
        };
        let is_lit = is_selected || state == PopState::Pushed;
        if is_lit {
            look = look.bg(hover).child(half(!is_selected && press.get()));
        } else if !self.disabled {
            look = state.paint(look, group.clone(), hover, hover);
        }
        let line_at = inner_width - AFTER_SPLIT_ARROW - SPLIT_ARROW.width - (SPLIT_ARROW_GAPS - AFTER_SPLIT_ARROW);
        let line = div().absolute().left(px(line_at)).top_0().w(px(1.)).h_full();
        if is_lit {
            look = look.child(line.bg(separator));
        } else if state == PopState::Free && !self.disabled {
            look = look.child(line.group_hover(group, move |style| style.bg(separator)));
        }
        let arrow = icon("general/buttonDropTriangle.svg").area(px(SPLIT_ARROW.width), px(SPLIT_ARROW.height));
        let arrow_top = ((inner_height - SPLIT_ARROW.height) / 2.).floor() + 1.;
        let arrow = div().absolute().left(px(inner_width - AFTER_SPLIT_ARROW - SPLIT_ARROW.width)).top(px(arrow_top)).child(arrow);
        let mut own = icon(self.icon).size(self.icon_size).disabled(self.disabled);
        if let Some(color) = self.stroke {
            own = own.stroke(color);
        }
        if let Some(color) = self.badge {
            own = own.badge(color);
        }
        let size = drawn_size(self.icon_size, self.badge, cx).map(f32::from);
        let place = |room: f32, size: f32| px(((room - size) / 2.).floor());
        let own = div().absolute().left(place(line_at, size.width)).top(place(inner_height, size.height)).child(own);
        button = button.child(look.child(arrow).child(own)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if self.disabled {
            return button.into_any_element();
        }
        let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<Pixels>::default()));
        let painted = bounds.clone();
        // `popupZone`, which goes to the button's end.
        let zone = px(width - arrow_part - inset_x);
        let is_arrow = move |bounds: gpui::Bounds<Pixels>, at: gpui::Point<Pixels>| at.x - bounds.left() >= zone;
        let (pressed, at) = (press.clone(), bounds.clone());
        button = button.capture_any_mouse_down(move |event, _, _| pressed.set(is_arrow(at.get(), event.position)));
        let area = gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let (act, act_bounds) = (self.on_click, self.on_click_bounds);
        button = button.child(area).on_click(move |event, window, cx| {
            if crate::press::skips(event) {
                return;
            }
            let bounds = bounds.get();
            if press.get() && !event.is_keyboard() {
                // `menu.show(this, DEFAULT_MINIMUM_BUTTON_SIZE.width + getInsets().left, getHeight())`.
                let left = px(MINIMUM_BUTTON_SIZE + inset_x);
                let under =
                    gpui::Bounds::new(bounds.origin + gpui::point(left, px(0.)), gpui::size(bounds.size.width - left, bounds.size.height));
                return menu(&under, window, cx);
            }
            if let Some(act) = &act {
                act(event, window, cx);
            }
            if let Some(act) = &act_bounds {
                act(&bounds, window, cx);
            }
        });
        crate::popup_window::opens_popup(button).into_any_element()
    }

    fn render_inner(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let radius = self.radius.unwrap_or_else(|| action_button::radius(theme));
        let hover = self.hover_background.unwrap_or_else(|| action_button::hover_background(theme));
        let pressed = self.pressed_background.unwrap_or_else(|| action_button::pressed_background(theme));
        // A toolbar's button (`ActionToolbarImpl`): the minimum button size and its insets, 26 by
        // 24, with the look's background and border inside the insets (`ActionButtonLook`). A
        // button given its own size (a stripe's, the main toolbar's) fills it.
        let (width, height, inset_x, inset_y) = match self.area.or(self.size.map(|size| gpui::size(size, size))) {
            Some(area) => (area.width, area.height, px(0.), px(0.)),
            None => (px(self.cell.size.width), px(self.cell.size.height), px(self.cell.inset_x), px(self.cell.inset_y)),
        };

        let mut icon = icon(self.icon).size(self.icon_size);
        if self.dark {
            icon = icon.dark();
        }
        if let Some(color) = self.stroke {
            icon = icon.stroke(color);
        }
        if let Some(color) = self.badge {
            icon = icon.badge(color);
        }
        let group = SharedString::from(format!("action-button-{}", self.id));
        let mut look = div()
            .id(SharedString::from(format!("{group}-look")))
            .absolute()
            .left(inset_x)
            .right(inset_x)
            .top(inset_y)
            .bottom(inset_y)
            .rounded(radius);
        let mut button =
            div().id(self.id.clone()).group(group.clone()).relative().flex().flex_none().items_center().justify_center().w(width).h(height);
        button = button.children(self.on_hover.clone().map(hover_area));
        // The drop-down mark shows whether or not the button is enabled, dimmed with it
        // (`ActionButton.paintButtonLook`, `getEnableOrDisable`).
        let dropdown = self.dropdown;
        let icon_size = self.icon_size;
        let drawn = drawn_size(icon_size, self.badge, cx);
        // `updateToolTipText`: no tooltip for an action without text.
        let help = self.help.or_else(|| {
            let (id, place) = self.action.as_ref()?;
            crate::popup_menu::ActionTexts::text(id, *place, cx)?;
            Some(crate::help_tooltip::HelpTooltip::for_action(id, *place, cx))
        });
        let own_text = help.as_ref().map(|help| help.title_text()).filter(|text| !text.is_empty());
        if let Some(help) = help {
            button = help.install_on(button, self.id.clone(), window, cx);
        }
        let mut state = PopState::Free;
        if !self.disabled {
            (button, state) = action_press(button, &self.id, window, cx);
        }
        let disabled = self.disabled;
        // `IconLook.getIconPosition`, and the default size's icon by the flex layout.
        let icon_place = self.area.map(|area| {
            let middle = |length: Pixels, icon: Pixels| ((length - icon) / 2.).floor();
            gpui::point(middle(area.width, drawn.width), middle(self.icon_area.unwrap_or(area.height), drawn.height))
        });
        let label = self.label.map(|label| label(group.clone()));
        let with_mark = move |icon: gpui::AnyElement| -> gpui::AnyElement {
            if let Some(place) = icon_place {
                return div().absolute().left(place.x).top(place.y).child(icon).into_any_element();
            }
            let Some(shift) = dropdown else { return icon };
            let mark = crate::icon(crate::icons::general::DROPDOWN).size(icon_size).disabled(disabled);
            // `ActionButtonLook.paintDownArrow`: at the end of the icon with its badge.
            let at = |drawn: Pixels| drawn - icon_size + px(shift);
            div()
                .relative()
                .w(drawn.width)
                .h(drawn.height)
                .child(icon)
                .child(div().absolute().left(at(drawn.width)).top(at(drawn.height)).child(mark))
                .into_any_element()
        };
        // `getPopState`: a selected toggle is pushed even while disabled.
        if self.disabled {
            if let Some((background, border)) = self.pushed {
                button = button.child(look.bg(background).border_1().border_color(border));
            } else if let Some((background, _)) = self.selected {
                button = button.child(look.bg(background));
            }
            return button.child(with_mark(icon.disabled(true).into_any_element()));
        }
        match (self.selected, self.pushed) {
            (Some((background, foreground)), _) => {
                look = look.bg(background);
                if let Some((hovered, pressed)) = self.selected_states {
                    look = state.paint(look, group.clone(), hovered, pressed);
                }
                if let Some(foreground) = foreground {
                    icon = icon.stroke(foreground);
                }
            }
            (None, Some((background, border))) => {
                look = look.bg(background).border_1().border_color(border);
            }
            (None, None) => {
                look = state.paint(look, group.clone(), hover, pressed);
            }
        }
        if let Some(focus) = &self.focus {
            let taken = focus.clone();
            button = crate::button::with_keys(button, focus, None)
                .on_any_mouse_down(|_, window, _| window.prevent_default())
                // `IdeMouseEventDispatcher.requestFocusInNonFocusedWindow`: only in a window that this press activates.
                .capture_any_mouse_down(move |event, window, cx| {
                    if event.first_mouse || !window.is_window_active() {
                        window.focus(&taken, cx);
                    }
                });
            if focus.is_focused(window) && window.is_window_active() {
                look = if self.focus_ring {
                    let ring = crate::darcula::focus_ring(f32::from(radius) * 2., cx.theme());
                    look.child(ring.top_0().left_0().size_full())
                } else {
                    look.border_1().border_color(action_button::focused_border(cx.theme()))
                };
            }
        }
        // `getIcon`: the hovered one also while the button is pressed.
        let icon = match self.hovered_icon.map(|hovered| crate::icon(hovered).size(icon_size)) {
            None => icon.into_any_element(),
            Some(hovered) => match state {
                PopState::Normal => icon.into_any_element(),
                PopState::Pushed => hovered.into_any_element(),
                PopState::Free => {
                    let plain = div().group_hover(group.clone(), |style| style.invisible()).child(icon);
                    let hovered = div().absolute().top_0().left_0().invisible().group_hover(group, |style| style.visible()).child(hovered);
                    div().relative().size(icon_size).child(plain).child(hovered).into_any_element()
                }
            },
        };
        button = button.child(look);
        if !self.draggable {
            button = button.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        }
        // `ActionButton.performAction`.
        let (action, performs) = (self.action, self.performs.map(|id| (id, own_text)));
        let before = move |cx: &mut App| {
            if let Some((id, text)) = &performs {
                crate::popup_menu::ActionListener::before(id, text.clone(), cx);
            } else if let Some((id, place)) = &action {
                let text = crate::popup_menu::ActionTexts::text(id, *place, cx);
                crate::popup_menu::ActionListener::before(id, text, cx);
            }
        };
        if let Some(handler) = self.on_click {
            let before = before.clone();
            button = button.on_click(move |event, window, cx| {
                if !crate::press::skips(event) {
                    before(cx);
                    handler(event, window, cx)
                }
            });
        }
        if let Some(handler) = self.on_click_bounds {
            let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
            let painted = bounds.clone();
            button = button
                .child(gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .on_click(move |event, window, cx| {
                    if !crate::press::skips(event) {
                        before(cx);
                        handler(&bounds.get(), window, cx)
                    }
                });
        }
        crate::popup_window::opens_popup(button.child(with_mark(icon)).children(label))
    }
}

impl RenderOnce for ActionButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unported = self.unported;
        let element = match self.split.take() {
            Some(menu) => self.render_split(menu, window, cx),
            None => self.render_inner(window, cx).into_any_element(),
        };
        crate::unported::wrap(element, unported)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, MouseDownEvent, MouseUpEvent, Render, TestAppContext, point};

    use super::*;

    struct Shown(FocusHandle);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(ActionButton::new("add", "expui/general/add.svg").focusable(&self.0).on_click(|_, _, _| {}))
        }
    }

    /// A press focuses the button only if it activates its window too.
    #[gpui::test]
    fn the_first_press_focuses_a_button(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (shown, mut cx) = cx.add_window_view(|_, cx| Shown(cx.focus_handle()));
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        for first_mouse in [false, true] {
            let (position, button, modifiers) = (point(px(8.), px(8.)), MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_event(MouseDownEvent { position, button, click_count: 1, modifiers, first_mouse });
            cx.simulate_event(MouseUpEvent { position, button, click_count: 1, modifiers });
            let focus = shown.read_with(cx, |shown, _| shown.0.clone());
            assert_eq!(cx.update(|window, _| focus.is_focused(window)), first_mouse);
        }
    }

    /// What a split button did last.
    #[derive(Default)]
    struct Split {
        done: Option<Option<gpui::Bounds<Pixels>>>,
        disabled: bool,
    }

    impl Render for Split {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (act, menu) = (cx.entity(), cx.entity());
            let button = ActionButton::new("split", "expui/run/run.svg").disabled(self.disabled);
            let button = button
                .on_click(move |_, _, cx| act.update(cx, |split, _| split.done = Some(None)))
                .split(move |bounds, _, cx| menu.update(cx, |split, _| split.done = Some(Some(*bounds))));
            let toolbar = crate::action_toolbar::ActionToolbar::new("toolbar").button(button.clone()).button(ActionButton::new("next", ""));
            // `SplitButton.getPreferredSize`: 41 beside another button's 26, and the toolbar's insets.
            assert_eq!(toolbar.preferred_width(cx.theme()), 14. + 41. + 26.);
            div().size_full().child(button)
        }
    }

    #[gpui::test]
    fn the_arrow_of_a_split_button_opens_its_menu(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (split, mut cx) = cx.add_window_view(|_, _| Split::default());
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let done = |x: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_click(point(px(x), px(12.)), gpui::Modifiers::none());
            split.update(cx, |split, _| split.done.take())
        };
        // `actionZone` and `popupZone`, as the reference has them; the menu opens at the button's 24th point.
        let under = gpui::Bounds::new(point(px(24.), px(0.)), gpui::size(px(17.), px(24.)));
        assert_eq!([1., 23., 24., 40.].map(|x| done(x, cx)), [Some(None), Some(None), Some(Some(under)), Some(Some(under))]);
        split.update(cx, |split, cx| {
            split.disabled = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let mut done = |x: f32| {
            cx.simulate_click(point(px(x), px(12.)), gpui::Modifiers::none());
            split.update(cx, |split, _| split.done.take())
        };
        assert_eq!([10., 30.].map(&mut done), [None, None]);
    }
}
