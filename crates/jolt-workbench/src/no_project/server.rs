//! The home of a server: what it is, how the connection stands, and the projects there.

use std::time::SystemTime;

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, App, Context, FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_protocol::DescribeMachine;
use jolt_ui::button::{self, Button};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::Machine;

use super::{BUTTON_GAP, GAP, LINE_GAP, NoProject, PADDING};
use crate::project_sidebar::{machine_icon, machine_name};
use crate::workers::servers::{self, Problem, Standing};
use crate::{open_folder_dialog, workers};

/// How the connection to a server stands, in a sentence.
pub(crate) fn connection_text(machine: &Machine, cx: &App) -> Option<SharedString> {
    let Machine::Server(name) = machine else { return None };
    match Standing::of(machine, cx) {
        Standing::Connected => None,
        Standing::NotConnected => Some("Not connected".into()),
        Standing::Lost { since, .. } => {
            Some(format!("Disconnected since {}. Files are read-only while disconnected.", time_of_day(since)).into())
        }
        Standing::Refused { failure, .. } => Some(Problem::of(&failure, &servers::find(name)).text),
        standing @ Standing::Connecting { .. } => standing.note(),
    }
}

pub(crate) fn time_of_day(time: SystemTime) -> String {
    time.duration_since(SystemTime::UNIX_EPOCH).map(|time| jolt_ui::date_format::time(time.as_secs() as i64)).unwrap_or_default()
}

impl NoProject {
    /// Asks a server what it is, if there is a connection to it.
    pub(super) fn describe_server(&mut self, cx: &mut Context<Self>) {
        let Some(machine @ Machine::Server(_)) = self.home().cloned() else { return };
        let is_known = self.description.as_ref().is_some_and(|(known, _)| *known == machine);
        if is_known || !matches!(Standing::of(&machine, cx), Standing::Connected) {
            return;
        }
        let asked = workers::ask_on(&machine, DescribeMachine {}, cx);
        cx.spawn(async move |this, cx| {
            let Some(description) = asked.await else { return };
            this.update(cx, |this, cx| {
                this.description = Some((machine, description));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Where the server is and what it runs, or what is wrong with the connection.
    fn server_text(&self, machine: &Machine, cx: &App) -> SharedString {
        let Machine::Server(name) = machine else { return Default::default() };
        let known = self.description.as_ref().filter(|(known, _)| known == machine);
        connection_text(machine, cx).unwrap_or_else(|| match known {
            Some((_, of)) => format!("{}@{}, {}", of.user, of.host, of.system).into(),
            None => servers::find(name).address.into(),
        })
    }

    pub(super) fn render_server_head(&self, machine: &Machine, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = window_theme::info_foreground(cx.theme());
        let name = div().flex().items_center().gap(px(LINE_GAP)).child(icon(machine_icon(machine)).size(px(16.)));
        let name = name.child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(machine_name(machine)));
        let title = div().flex_1().min_w_0().flex().flex_col().gap(px(LINE_GAP)).child(name);
        let title = title.child(div().text_color(muted).child(self.server_text(machine, cx)));
        let connects = matches!(Standing::of(machine, cx), Standing::NotConnected | Standing::Lost { .. } | Standing::Refused { .. });
        let (folder, connect) = (machine.clone(), machine.clone());
        // The room that a button has around it for its focus is part of the padding and of the gap.
        let buttons = div()
            .flex_none()
            .m(px(-button::INSETS))
            .flex()
            .gap(px(BUTTON_GAP - 2. * button::INSETS))
            .when(connects, |buttons| {
                buttons.child(Button::new("connect", "Connect").on_click(move |_, _, cx| workers::connect(&connect, cx)))
            })
            .child(
                Button::new("open-folder", "Open Folder\u{2026}")
                    .on_click(move |_, window, cx| open_folder_dialog::show(Some(&folder), window, cx)),
            );
        div().px(px(PADDING)).flex().flex_wrap().items_center().justify_between().gap(px(GAP)).child(title).child(buttons)
    }

    /// The table of the projects there, `room` wide.
    pub(super) fn render_server(&self, machine: &Machine, room: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_table(room, window, cx).unwrap_or_else(|| {
            let muted = window_theme::info_foreground(cx.theme());
            let text = format!("No projects on {}", machine_name(machine));
            div().px(px(PADDING)).text_color(muted).child(text).into_any_element()
        })
    }

    pub(super) fn describe_home(&self, machine: &Machine, cx: &App) -> Vec<String> {
        vec![format!("{}\t{}", machine_name(machine), self.server_text(machine, cx))]
    }
}
