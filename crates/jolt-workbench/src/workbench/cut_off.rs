//! What the window of a project on a server shows while there is no connection. Before the first one there is a page in place of the
//! tool windows and the editors, afterwards only the server's name in the toolbar.

use std::time::Duration;

use gpui::{AnyElement, App, Context, IntoElement, SharedString};
use jolt_ui::button::Button;
use jolt_util::machine_path::Machine;

use super::Workbench;
use crate::connect_dialog;
use crate::main_toolbar::ServerWidget;
use crate::no_project::{connection_text, state_page};
use crate::project_sidebar::{machine_name, name_of, next_try};
use crate::workers::{self, servers::Standing};
use jolt_ui::ActiveTheme as _;

impl Workbench {
    /// The server's name in the toolbar, while there is no connection to it.
    pub(super) fn server_widget(&self, cx: &App) -> Option<ServerWidget> {
        let machine = self.root.machine();
        let color = Standing::of(&machine, cx).trouble_color(cx.theme())?;
        let tooltip = connection_text(&machine, cx).unwrap_or_default();
        Some(ServerWidget { name: machine_name(&machine), color, tooltip })
    }

    /// Whether anything of the project could be read so far.
    pub(super) fn note_connection(&mut self, cx: &mut Context<Self>) {
        let machine = self.root.machine();
        self.was_connected = self.was_connected || workers::servers::is_connected(&machine, cx);
        // Paths show from the user's own folder once that is known.
        let knows_home = jolt_util::home::on(&machine).is_some();
        if !std::mem::replace(&mut self.knows_home, knows_home) && knows_home {
            self.project_view.update(cx, |view, cx| view.refresh(cx));
        }
    }

    /// The page in place of a project that nothing is known of yet.
    pub(super) fn render_waiting(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let machine = self.root.machine();
        let Machine::Server(server) = &machine else { return None };
        if self.was_connected {
            return None;
        }
        let name = machine_name(&machine);
        let connect = || {
            let machine = machine.clone();
            move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| workers::connect(&machine, cx)
        };
        let standing = Standing::of(&machine, cx);
        let mut buttons = Vec::new();
        let (title, text): (String, SharedString) = match &standing {
            Standing::Lost { next, .. } => {
                buttons.push(Button::new("try-now", "Try Now").default_button(true).on_click(connect()));
                (format!("No connection to {name}"), next.map(next_try).unwrap_or_else(|| "Connecting\u{2026}".into()))
            }
            Standing::Refused { .. } => {
                buttons.push(Button::new("try-again", "Try Again").default_button(true).on_click(connect()));
                (format!("Cannot connect to {name}"), connection_text(&machine, cx).unwrap_or_default())
            }
            Standing::NotConnected | Standing::Connecting { .. } | Standing::Connected => {
                let text = match &standing {
                    Standing::Connecting { sent: Some(_) } => standing.note(),
                    _ => Some(format!("Opening {}", name_of(&self.root)).into()),
                };
                (format!("Connecting to {name}\u{2026}"), text.unwrap_or_default())
            }
        };
        if !buttons.is_empty() {
            let server = server.clone();
            let edit = move |_: &gpui::ClickEvent, window: &mut gpui::Window, cx: &mut App| connect_dialog::edit(&server, window, cx);
            buttons.push(Button::new("edit-connection", "Edit Connection\u{2026}").on_click(edit));
        }
        self.waiting = matches!(standing, Standing::Lost { .. }).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
        });
        let has_failed = matches!(standing, Standing::Refused { .. });
        Some(state_page(title, has_failed, &text, buttons, cx).into_any_element())
    }
}
