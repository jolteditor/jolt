// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/ToolbarDecorator.java
// - platform/platform-api/src/com/intellij/ui/CommonActionsPanel.java

//! A list, table or tree with a toolbar of add, remove, edit and move buttons over it
//! (`ToolbarDecorator.createPanel` with the toolbar at the top): the panel's line border, the
//! toolbar's line under it, and the component in a scroll pane below.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder as _, px,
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

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ToolbarDecorator {
    id: SharedString,
    content: AnyElement,
    buttons: Vec<(DecoratorButton, bool, Option<Handler>)>,
    bottom_border: bool,
}

impl ToolbarDecorator {
    /// `createDecorator(component)`.
    pub fn new(id: impl Into<SharedString>, content: impl IntoElement) -> Self {
        Self { id: id.into(), content: content.into_any_element(), buttons: Vec::new(), bottom_border: true }
    }

    /// A button, `enabled` as its updater says, running `handler`
    /// (`setAddAction`, `setRemoveActionUpdater` and the like), in the order of `Buttons`.
    pub fn button(
        mut self,
        button: DecoratorButton,
        enabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.buttons.push((button, enabled, Some(Box::new(handler))));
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
        for (index, (button, enabled, handler)) in buttons.into_iter().enumerate() {
            let mut action = ActionButton::new(ElementId::NamedInteger(self.id.clone(), index as u64), button.icon())
                .disabled(!enabled)
                .help(HelpTooltip::new(button.text()).shortcut(button.shortcut(cx)));
            if let (true, Some(handler)) = (enabled, handler) {
                action = action.on_click(handler);
            }
            toolbar = toolbar.button(action);
        }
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
                    .child(toolbar),
            )
            .child(div().flex_1().min_h_0().child(self.content))
    }
}
