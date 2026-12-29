// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/ToolbarDecorator.java
// - platform/platform-api/src/com/intellij/ui/CommonActionsPanel.java

//! A list, table or tree with a toolbar of add, remove, edit and move buttons over it
//! (`ToolbarDecorator.createPanel` with the toolbar at the top): the panel's line border, the
//! toolbar's line under it, and the component in a scroll pane below.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement, Render,
    RenderOnce, SharedString, Styled, Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use crate::ActiveTheme;
use crate::action_button::ActionButton;
use crate::action_toolbar::{self, ActionToolbar};
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::ActionShortcuts;

/// `IdeBorderFactory.createBorder(SideBorder.ALL)`: the panel's border.
pub const BORDER: f32 = 1.;
/// The toolbar's line on its side toward the component (`CustomLineBorder`).
pub const TOOLBAR_LINE: f32 = 1.;

/// `CommonActionsPanel.Buttons`, with their icons.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DecoratorButton {
    Add,
    Remove,
    Edit,
    Up,
    Down,
}

impl DecoratorButton {
    fn icon(self) -> &'static str {
        match self {
            Self::Add => "expui/general/add.svg",
            Self::Remove => "expui/general/remove.svg",
            Self::Edit => "expui/general/edit.svg",
            Self::Up => "expui/general/moveUp.svg",
            Self::Down => "expui/general/moveDown.svg",
        }
    }

    /// `button.text.*` (`messages.UIBundle`).
    fn text(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Remove => "Remove",
            Self::Edit => "Edit",
            Self::Up => "Up",
            Self::Down => "Down",
        }
    }

    /// `CommonActionsPanel.getCommonShortcut`, as the tooltip shows it.
    pub fn shortcut(self, cx: &App) -> Option<SharedString> {
        let mac = cfg!(target_os = "macos");
        let text = |stroke| Some(crate::keymap_text::shortcut_text(&[stroke]).into());
        match self {
            Self::Add => ActionShortcuts::text("NewElement", cx),
            Self::Remove if mac => text((false, false, false, true, "backspace")),
            Self::Remove => text((false, true, false, false, "delete")),
            Self::Edit => text((false, false, false, false, "enter")),
            // `CommonShortcuts.MOVE_UP`, `MOVE_DOWN`.
            Self::Up => text((false, true, false, false, "up")),
            Self::Down => text((false, true, false, false, "down")),
        }
    }
}

/// `CommonActionsPanel.getCommonShortcut`: the keys that press the button from the component.
pub fn presses(button: DecoratorButton, stroke: &gpui::Keystroke, cx: &App) -> bool {
    let mac = cfg!(target_os = "macos");
    let is =
        |key: &'static str| gpui::Keystroke::parse(key).is_ok_and(|other| other.key == stroke.key && other.modifiers == stroke.modifiers);
    match button {
        DecoratorButton::Add => crate::popup_menu::ActionKeystrokes::matches("NewElement", stroke, cx),
        // And `registerDeleteHook`'s keys.
        DecoratorButton::Remove => is(if mac { "cmd-backspace" } else { "alt-delete" }) || is("delete") || is("backspace"),
        DecoratorButton::Edit => is("enter"),
        DecoratorButton::Up => is("alt-up"),
        DecoratorButton::Down => is("alt-down"),
    }
}

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type BoundsHandler = Rc<dyn Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static>;

/// An action after the buttons (`addExtraAction`), given the bounds of its button, under which a popup goes. They are empty when a key
/// in the component runs it.
pub struct ExtraAction {
    icon: SharedString,
    text: SharedString,
    shortcut: Option<gpui::Keystroke>,
    enabled: bool,
    handler: BoundsHandler,
}

impl ExtraAction {
    pub fn new(
        icon: impl Into<SharedString>,
        text: impl Into<SharedString>,
        handler: impl Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { icon: icon.into(), text: text.into(), shortcut: None, enabled: true, handler: Rc::new(handler) }
    }

    /// The key that runs it from the component, which its tooltip shows too (`registerCustomShortcutSet`).
    pub fn shortcut(mut self, shortcut: Option<gpui::Keystroke>) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// What follows the buttons.
enum Extra {
    Action(ExtraAction),
    /// A `JSeparator` 20 pixels high.
    Separator,
    /// A component of its own, this wide and high (`CustomComponentAction`).
    Custom(f32, f32, CustomItem),
}

type CustomItem = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// `AnActionButtonSeparator.SEPARATOR_HEIGHT`.
const SEPARATOR_HEIGHT: f32 = 20.;

/// A key as tooltips and menus show it.
pub(crate) fn key_text(key: &gpui::Keystroke) -> SharedString {
    let held = &key.modifiers;
    crate::keymap_text::shortcut_text(&[(held.control, held.alt, held.shift, held.platform, &key.key)]).into()
}

#[derive(IntoElement)]
pub struct ToolbarDecorator {
    id: SharedString,
    /// The component and what tells whether it has the focus.
    content: Option<(AnyElement, FocusHandle)>,
    buttons: Vec<(DecoratorButton, bool, Handler)>,
    /// The Add button's popup, and whether its icon tells of it.
    add_popup: Option<(BoundsHandler, bool)>,
    extras: Vec<Extra>,
    /// At the toolbar's right end.
    end: Option<AnyElement>,
    bottom_border: bool,
}

impl ToolbarDecorator {
    /// `createDecorator(component)`.
    pub fn new<T: Render + Focusable>(id: impl Into<SharedString>, component: &Entity<T>, cx: &App) -> Self {
        let content = (component.clone().into_any_element(), component.focus_handle(cx));
        Self { content: Some(content), ..Self::buttons_only(id) }
    }

    /// The buttons for a component that is elsewhere (see [`Self::actions_panel`]).
    pub fn buttons_only(id: impl Into<SharedString>) -> Self {
        Self { id: id.into(), content: None, buttons: Vec::new(), add_popup: None, extras: Vec::new(), end: None, bottom_border: true }
    }

    /// A button, `enabled` as its updater says, running `handler`
    /// (`setAddAction`, `setRemoveActionUpdater` and the like), in the order of `Buttons`.
    pub fn button(
        mut self,
        button: DecoratorButton,
        enabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.buttons.push((button, enabled, Rc::new(handler)));
        self
    }

    /// The Add button showing a popup (`LayeredIcon.ADD_WITH_DROPDOWN`), given the button's bounds, under which it goes.
    pub fn add_popup(mut self, handler: impl Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.add_popup = Some((Rc::new(handler), true));
        self.button(DecoratorButton::Add, true, |_, _, _| {})
    }

    /// The Add button with its own icon, showing a popup all the same.
    pub fn add_menu(mut self, handler: impl Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.add_popup = Some((Rc::new(handler), false));
        self.button(DecoratorButton::Add, true, |_, _, _| {})
    }

    /// `setAddActionUpdater`: whether the Add button works.
    pub fn add_enabled(mut self, enabled: bool) -> Self {
        for button in self.buttons.iter_mut().filter(|(button, ..)| *button == DecoratorButton::Add) {
            button.1 = enabled;
        }
        self
    }

    /// `addExtraAction`.
    pub fn extra(
        self,
        icon: impl Into<SharedString>,
        text: impl Into<SharedString>,
        enabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let handler = move |_: &gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut App| handler(&ClickEvent::default(), window, cx);
        self.extra_action(ExtraAction::new(icon, text, handler).enabled(enabled))
    }

    /// The same with a shortcut, or with a popup.
    pub fn extra_action(mut self, action: ExtraAction) -> Self {
        self.extras.push(Extra::Action(action));
        self
    }

    /// A line between the actions.
    pub fn separator(mut self) -> Self {
        self.extras.push(Extra::Separator);
        self
    }

    /// A component of its own among the actions, which makes a lower toolbar as high as it is.
    pub fn custom(mut self, width: f32, height: f32, render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.extras.push(Extra::Custom(width, height, Rc::new(render)));
        self
    }

    /// A component at the right end, as high as the toolbar (`getActionsPanel().add(EAST)`).
    pub fn at_end(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    /// `setPanelBorder` with a line on every side but the bottom.
    pub fn open_bottom(mut self) -> Self {
        self.bottom_border = false;
        self
    }

    /// The panel's minimum size around a component's scroll pane of `content` minimum size: the
    /// toolbar's (`CommonActionsPanel`'s toolbar: the expand icon by a minimum button, no insets,
    /// and its line) over it, and the border on each side.
    pub fn minimum_size(content: gpui::Size<f32>) -> gpui::Size<f32> {
        let toolbar = gpui::size(action_toolbar::EXPAND_ICON_SIZE, action_toolbar::MINIMUM_BUTTON_SIZE + TOOLBAR_LINE);
        gpui::size(content.width.max(toolbar.width) + 2. * BORDER, content.height + toolbar.height + 2. * BORDER)
    }

    /// The panel's preferred size around a component's scroll pane of `content` size: the
    /// toolbar (its buttons' height and its line) and the border on each side.
    pub fn preferred_size(content: gpui::Size<f32>) -> gpui::Size<f32> {
        gpui::size(content.width + 2. * BORDER, content.height + action_toolbar::BUTTON_HEIGHT + TOOLBAR_LINE + 2. * BORDER)
    }
}

/// Runs the handler of the button that a key pressed in the component presses. Returns whether there is one.
pub type ButtonKeys = Rc<dyn Fn(&gpui::Keystroke, &mut Window, &mut App) -> bool>;

impl ToolbarDecorator {
    /// `getActionsPanel`: the toolbar and its line alone, for a component that isn't in the panel with it, and the keys.
    pub fn actions_panel(self, cx: &App) -> (AnyElement, ButtonKeys) {
        let border = cx.theme().color_or("Borders.color", 0x2B2D30);
        let mut buttons = self.buttons;
        buttons.sort_by_key(|(button, ..)| *button as u8);
        // `CommonActionsPanel`: the toolbar's border cleared, so its buttons start at its edges.
        let custom = |extra: &Extra| if let Extra::Custom(_, height, _) = extra { *height } else { 0. };
        let height = self.extras.iter().map(custom).fold(action_toolbar::BUTTON_HEIGHT, f32::max);
        let mut toolbar = ActionToolbar::new(self.id.clone()).insets_x(0., 0.).height(height);
        let add_bounds = Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
        let mut keys: Vec<(DecoratorButton, Handler)> = Vec::new();
        let mut extra_keys: Vec<(gpui::Keystroke, BoundsHandler)> = Vec::new();
        let count = buttons.len();
        for (index, (button, enabled, handler)) in buttons.into_iter().enumerate() {
            let mut action = ActionButton::new(ElementId::NamedInteger(self.id.clone(), index as u64), button.icon())
                .disabled(!enabled)
                .help(HelpTooltip::new(button.text()).shortcut(button.shortcut(cx)));
            let popup = self.add_popup.clone().filter(|_| button == DecoratorButton::Add);
            if !enabled {
                if popup.is_some_and(|(_, tells)| tells) {
                    action = action.dropdown_layer();
                }
            } else if let Some((popup, tells)) = popup {
                let bounds = add_bounds.clone();
                keys.push((
                    button,
                    Rc::new({
                        let popup = popup.clone();
                        move |_, window, cx| popup(&bounds.get(), window, cx)
                    }),
                ));
                action = if tells { action.dropdown_layer() } else { action };
                action = action.on_click_bounds(move |bounds, window, cx| popup(bounds, window, cx));
            } else {
                keys.push((button, handler.clone()));
                action = action.on_click(move |event, window, cx| handler(event, window, cx));
            }
            toolbar = toolbar.button(action);
        }
        for (index, extra) in self.extras.into_iter().enumerate() {
            let extra = match extra {
                Extra::Action(extra) => extra,
                Extra::Separator => {
                    toolbar = toolbar.custom(crate::titled_separator::VERTICAL_WIDTH, move |_, cx| {
                        let line = crate::titled_separator::vertical_separator(SEPARATOR_HEIGHT, cx);
                        div().h(px(height)).flex().items_center().child(line).into_any_element()
                    });
                    continue;
                }
                Extra::Custom(width, _, render) => {
                    toolbar = toolbar.custom(width, move |window, cx| render(window, cx));
                    continue;
                }
            };
            let id = ElementId::NamedInteger(self.id.clone(), (count + index) as u64);
            let help = HelpTooltip::new(extra.text).shortcut(extra.shortcut.as_ref().map(key_text));
            let mut action = ActionButton::new(id, extra.icon).disabled(!extra.enabled).help(help);
            if extra.enabled {
                extra_keys.extend(extra.shortcut.map(|key| (key, extra.handler.clone())));
                action = action.on_click_bounds(move |bounds, window, cx| (extra.handler)(bounds, window, cx));
            }
            toolbar = toolbar.button(action);
        }
        // The Add button is the first, in the toolbar's corner.
        let record = gpui::canvas(
            move |bounds, _, _| {
                let size = gpui::size(px(action_toolbar::BUTTON_WIDTH), px(action_toolbar::BUTTON_HEIGHT));
                add_bounds.set(gpui::Bounds::new(bounds.origin, size));
            },
            |_, _, _, _| {},
        );
        let panel = div()
            .flex_none()
            .h(px(height + TOOLBAR_LINE))
            .border_b(px(TOOLBAR_LINE))
            .border_color(border)
            .relative()
            .child(record.absolute().size_full())
            .child(match self.end {
                Some(end) => div()
                    .size_full()
                    .flex()
                    .child(div().flex_1().min_w_0().child(toolbar))
                    .child(div().flex_none().child(end))
                    .into_any_element(),
                None => toolbar.into_any_element(),
            });
        let press = move |stroke: &gpui::Keystroke, window: &mut Window, cx: &mut App| {
            if let Some((_, press)) = keys.iter().find(|(button, _)| presses(*button, stroke, cx)).cloned() {
                press(&ClickEvent::default(), window, cx);
                return true;
            }
            let is_pressed = |key: &gpui::Keystroke| key.key == stroke.key && key.modifiers == stroke.modifiers;
            let Some((_, press)) = extra_keys.iter().find(|(key, _)| is_pressed(key)).cloned() else { return false };
            press(&Default::default(), window, cx);
            true
        };
        (panel.into_any_element(), Rc::new(press))
    }
}

/// The Edit button's Enter, which the component or its dialog would otherwise take first
/// (`registerCustomShortcutSet` on the component: actions go before a component's own keys).
struct EditKey {
    pressed: Rc<RefCell<Option<(FocusHandle, ButtonKeys)>>>,
    _keys: Subscription,
}

impl EditKey {
    fn new(cx: &mut App) -> Self {
        let pressed: Rc<RefCell<Option<(FocusHandle, ButtonKeys)>>> = Rc::default();
        let current = pressed.clone();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if !presses(DecoratorButton::Edit, &event.keystroke, cx) {
                return;
            }
            let press = current.borrow().as_ref().filter(|(focus, _)| focus.is_focused(window)).map(|(_, press)| press.clone());
            if press.is_some_and(|press| press(&event.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        });
        Self { pressed, _keys: keys }
    }
}

impl RenderOnce for ToolbarDecorator {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x2B2D30);
        let bottom_border = self.bottom_border;
        let edit = window.use_keyed_state(self.id.clone(), cx, |_, cx| EditKey::new(cx));
        let (content, focus) = self.content.take().unzip();
        let (toolbar, press) = self.actions_panel(cx);
        edit.read(cx).pressed.replace(focus.map(|focus| (focus, press.clone())));
        div()
            .size_full()
            .flex()
            .flex_col()
            .border(px(BORDER))
            .when(!bottom_border, |panel| panel.border_b_0())
            .border_color(border)
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_key_down(move |event, window, cx| {
                        if press(&event.keystroke, window, cx) {
                            cx.stop_propagation();
                        }
                    })
                    .children(content),
            )
    }
}
