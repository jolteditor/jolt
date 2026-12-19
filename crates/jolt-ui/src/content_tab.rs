// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ContentTabLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/BaseLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java (paintComponent)

//! A content tab in a tool window header (`ContentTabLabel`): the content's name between the
//! header tab insets, over the Islands tab pill that `TabContentLayout.paintComponent` paints for
//! it.

use gpui::{App, ClickEvent, ElementId, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled, Window, div, prelude::*};

use crate::current_theme::tool_window;
use crate::{ActiveTheme as _, islands_tab};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ContentTab {
    id: ElementId,
    title: SharedString,
    selected: bool,
    active: bool,
    multiple: bool,
    on_click: Option<ClickHandler>,
}

impl ContentTab {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), title: title.into(), selected: false, active: false, multiple: false, on_click: None }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Whether the tool window is active, which paints the selected tab's pill as focused.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Whether the tool window holds more than one content, which colors the selected tab's text
    /// as an underlined tab's (`getActiveFg`, `getPassiveFg`).
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ContentTab {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let height = tool_window::header_height(theme);
        let insets = tool_window::tab_insets(theme);
        let group = SharedString::from(format!("content-tab-{}", self.title));
        let foreground = if self.multiple && self.selected {
            tool_window::underlined_tab_foreground(theme, self.active)
        } else {
            tool_window::header_tab_foreground(theme)
        };
        div()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex_none()
            .h(height)
            .flex()
            .items_center()
            .pl(insets.left)
            .pr(insets.right)
            .child(islands_tab::pill(height, false, self.active, self.selected, group, theme))
            .child(div().relative().whitespace_nowrap().text_color(foreground).child(self.title))
            .when_some(self.on_click, |d, handler| d.on_click(handler))
    }
}
