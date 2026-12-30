//! The page of a group: the groups and projects in it, in the table that this computer's home has.

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use jolt_ui::button::{self, Button};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::icons::nodes;
use jolt_ui::{ActiveTheme as _, icon};

use super::{BUTTON_GAP, GAP, LINE_GAP, NoProject, PADDING};
use crate::groups::GroupId;
use crate::project_sidebar::{CLOSE_ALL_TEXT, OPEN_ALL_TEXT};
use crate::projects_window;

impl NoProject {
    /// The group's name after those of the groups that it is in, and what opens and closes all of its projects.
    pub(super) fn render_group_head(&self, id: GroupId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let list = self.sidebar.read(cx);
        let (closed, open) = (list.closed_in(id), list.open_in(id));
        let mut around = list.group_names(id);
        let name = around.pop().unwrap_or_default();
        let muted = window_theme::info_foreground(cx.theme());
        let around = around.into_iter().map(|name| div().flex_none().text_color(muted).child(format!("{name} /")));
        let title = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(LINE_GAP))
            .child(icon(nodes::FOLDER).size(px(16.)))
            .children(around)
            .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name));
        let open_all = Button::new("open-all", OPEN_ALL_TEXT).enabled(!closed.is_empty());
        let close_all = Button::new("close-all", CLOSE_ALL_TEXT).enabled(!open.is_empty());
        // The room that a button has around it for its focus is part of the padding and of the gap.
        let buttons = div()
            .flex_none()
            .m(px(-button::INSETS))
            .flex()
            .gap(px(BUTTON_GAP - 2. * button::INSETS))
            .child(open_all.on_click(move |_, _, cx| projects_window::open_waiting(closed.clone(), cx)))
            .child(close_all.on_click(move |_, _, cx| projects_window::close_projects(open.clone(), cx)));
        div().px(px(PADDING)).flex().flex_wrap().items_center().justify_between().gap(px(GAP)).child(title).child(buttons)
    }

    /// The table, `room` wide, or how something gets into the group.
    pub(super) fn render_group(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_table(room, window, cx).unwrap_or_else(|| {
            let muted = window_theme::info_foreground(cx.theme());
            let line = |text: &'static str| div().child(text);
            div()
                .px(px(PADDING))
                .flex()
                .flex_col()
                .gap(px(LINE_GAP))
                .child(line("No projects in this group"))
                .child(
                    line("Drag a project onto the group in the list, or select Move to Group in the menu of a project.").text_color(muted),
                )
                .map(IntoElement::into_any_element)
        })
    }
}
