// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/ToolbarDecorator.java
// - platform/platform-api/src/com/intellij/ui/CommonActionsPanel.java

//! A list, table or tree with a toolbar of add, remove, edit and move buttons over it
//! (`ToolbarDecorator.createPanel` with the toolbar at the top): the panel's line border, the
//! toolbar's line under it, and the component in a scroll pane below.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    div, prelude::FluentBuilder as _, px,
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
    fn shortcut(self, cx: &App) -> Option<SharedString> {
        let mac = cfg!(target_os = "macos");
        match self {
            Self::Add => ActionShortcuts::text("NewElement", cx),
            Self::Remove => Some(if mac { "⌘⌫" } else { "Alt+Delete" }.into()),
            Self::Edit => Some(if mac { "⏎" } else { "Enter" }.into()),
            // `CommonShortcuts.MOVE_UP`, `MOVE_DOWN`.
            Self::Up => Some(if mac { "⌥↑" } else { "Alt+Up" }.into()),
            Self::Down => Some(if mac { "⌥↓" } else { "Alt+Down" }.into()),
        }
    }
}

/// `CommonActionsPanel.getCommonShortcut`: the keys that press the button from the component.
fn presses(button: DecoratorButton, stroke: &gpui::Keystroke, cx: &App) -> bool {
    let mac = cfg!(target_os = "macos");
    let is =
        |key: &'static str| gpui::Keystroke::parse(key).is_ok_and(|other| other.key == stroke.key && other.modifiers == stroke.modifiers);
    match button {
        DecoratorButton::Add => crate::popup_menu::ActionKeystrokes::matches("NewElement", stroke, cx),
        DecoratorButton::Remove => is(if mac { "cmd-backspace" } else { "alt-delete" }),
        DecoratorButton::Edit => is("enter"),
        DecoratorButton::Up => is("alt-up"),
        DecoratorButton::Down => is("alt-down"),
    }
}

type Handler = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type BoundsHandler = std::rc::Rc<dyn Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static>;

/// An action after the buttons (`addExtraAction`).
struct Extra {
    icon: SharedString,
    text: SharedString,
    enabled: bool,
    handler: Handler,
}

#[derive(IntoElement)]
pub struct ToolbarDecorator {
    id: SharedString,
    content: AnyElement,
    buttons: Vec<(DecoratorButton, bool, Handler)>,
    /// The Add button's popup, and whether its icon tells of it.
    add_popup: Option<(BoundsHandler, bool)>,
    extras: Vec<Extra>,
    bottom_border: bool,
}

impl ToolbarDecorator {
    /// `createDecorator(component)`.
    pub fn new(id: impl Into<SharedString>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            buttons: Vec::new(),
            add_popup: None,
            extras: Vec::new(),
            bottom_border: true,
        }
    }

    /// A button, `enabled` as its updater says, running `handler`
    /// (`setAddAction`, `setRemoveActionUpdater` and the like), in the order of `Buttons`.
    pub fn button(
        mut self,
        button: DecoratorButton,
        enabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.buttons.push((button, enabled, std::rc::Rc::new(handler)));
        self
    }

    /// The Add button showing a popup (`LayeredIcon.ADD_WITH_DROPDOWN`), given the button's bounds, under which it goes.
    pub fn add_popup(mut self, handler: impl Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.add_popup = Some((std::rc::Rc::new(handler), true));
        self.button(DecoratorButton::Add, true, |_, _, _| {})
    }

    /// The Add button with its own icon, showing a popup all the same.
    pub fn add_menu(mut self, handler: impl Fn(&gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.add_popup = Some((std::rc::Rc::new(handler), false));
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
        mut self,
        icon: impl Into<SharedString>,
        text: impl Into<SharedString>,
        enabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.extras.push(Extra { icon: icon.into(), text: text.into(), enabled, handler: std::rc::Rc::new(handler) });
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

impl RenderOnce for ToolbarDecorator {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x2B2D30);
        let mut buttons = self.buttons;
        buttons.sort_by_key(|(button, ..)| *button as u8);
        // `CommonActionsPanel`: the toolbar's border cleared, so its buttons start at its edges.
        let mut toolbar = ActionToolbar::new(self.id.clone()).insets_x(0., 0.).height(action_toolbar::BUTTON_HEIGHT);
        let add_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
        let mut keys: Vec<(DecoratorButton, Handler)> = Vec::new();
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
                    std::rc::Rc::new({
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
            let id = ElementId::NamedInteger(self.id.clone(), (count + index) as u64);
            let mut action = ActionButton::new(id, extra.icon).disabled(!extra.enabled).help(HelpTooltip::new(extra.text));
            if extra.enabled {
                action = action.on_click(move |event, window, cx| (extra.handler)(event, window, cx));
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .border(px(BORDER))
            .when(!self.bottom_border, |panel| panel.border_b_0())
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .h(px(action_toolbar::BUTTON_HEIGHT + TOOLBAR_LINE))
                    .border_b(px(TOOLBAR_LINE))
                    .border_color(border)
                    .relative()
                    .child(record.absolute().size_full())
                    .child(toolbar),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_key_down(move |event, window, cx| {
                        if let Some((_, press)) = keys.iter().find(|(button, _)| presses(*button, &event.keystroke, cx)) {
                            press(&ClickEvent::default(), window, cx);
                            cx.stop_propagation();
                        }
                    })
                    .child(self.content),
            )
    }
}
