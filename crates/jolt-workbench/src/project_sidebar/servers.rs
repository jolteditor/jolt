//! The lines of servers in the list, and what can be done with a server there.

use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement as _, ParentElement as _, Pixels, Point, SharedString, Styled as _,
    Window, div, px,
};
use jolt_protocol::{ListTerminals, StopWorker};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::fonts::small_font_size;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::general;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuItem};
use jolt_ui::tree::CellState;
use jolt_ui::{ActionButton, ActiveTheme as _, Theme, icon};
use jolt_util::machine_path::Machine;

use super::lines::{buttons, line, line_end};
use super::listing::Item;
use super::{ADD_TEXT, LAPTOP, ProjectSidebar, machine_name};
use crate::clone_dialog;
use crate::main_toolbar::ToolbarWidget;
use crate::terminal::closing;
use crate::workers::servers::{self, Problem, Standing};
use crate::{connect_dialog, connection_popup, open_folder_dialog, projects_window, workers};

pub(crate) const SERVER: &str = "own/server.svg";

/// The text color of what isn't right but gets better by itself.
pub(crate) fn warning_foreground(theme: &Theme) -> Hsla {
    theme.color_or("Label.warningForeground", if theme.is_dark() { 0xBA9752 } else { 0xA46704 })
}

pub(crate) fn error_foreground(theme: &Theme) -> Hsla {
    theme.color_or("Label.errorForeground", 0xF0717A)
}

pub(crate) fn machine_icon(machine: &Machine) -> &'static str {
    if *machine == Machine::Local { LAPTOP } else { SERVER }
}

impl Standing {
    /// The color of something that only shows while there is no connection.
    pub fn trouble_color(&self, theme: &Theme) -> Option<Hsla> {
        self.is_trouble().then(|| self.color(theme))
    }

    /// The color of what says how the connection stands.
    fn color(&self, theme: &Theme) -> Hsla {
        match self {
            Self::Lost { .. } => warning_foreground(theme),
            Self::Refused { .. } => error_foreground(theme),
            _ => window_theme::info_foreground(theme),
        }
    }
}

/// The time until Jolt tries again, in whole seconds.
fn seconds_until(next: Instant) -> u64 {
    next.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64
}

/// A dot on the icon of a server that Jolt has no connection to, for the folded list.
pub(super) fn trouble_dot(machine: &Machine, cx: &App) -> Option<AnyElement> {
    const SIZE: f32 = 7.;
    const RING: f32 = 1.5;
    let standing = Standing::of(machine, cx);
    let dot = div().absolute().right(px(-3.)).bottom(px(-3.)).size(px(SIZE + 2. * RING)).p(px(RING)).rounded_full();
    let dot = dot.bg(window_theme::background(cx.theme()));
    standing.is_trouble().then(|| dot.child(div().size_full().rounded_full().bg(standing.color(cx.theme()))).into_any_element())
}

/// When Jolt tries to connect again.
pub(crate) fn next_try(at: Instant) -> SharedString {
    format!("Next try in {} s", seconds_until(at)).into()
}

impl ProjectSidebar {
    /// What the line below a server says, and what a click on it does.
    pub(super) fn trouble_text(&self, machine: &Machine, cx: &App) -> Option<(SharedString, &'static str)> {
        let Machine::Server(name) = machine else { return None };
        match Standing::of(machine, cx) {
            Standing::Lost { next: Some(next), .. } => Some((next_try(next), "Try Now")),
            Standing::Lost { next: None, .. } => Some(("Connecting\u{2026}".into(), "")),
            Standing::Refused { failure, .. } => Some((Problem::of(&failure, &servers::find(name)).short, "Details")),
            _ => None,
        }
    }

    pub(super) fn trouble_clicked(&mut self, name: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let machine = Machine::Server(name);
        match Standing::of(&machine, cx) {
            Standing::Refused { .. } => {
                let row = self.tree.read(cx).renderer_bounds(&Item::Trouble(machine_name(&machine).as_ref().into()), 0.);
                connection_popup::show(&machine, row.map(|row| gpui::point(row.left(), row.bottom())), window, cx);
            }
            _ => workers::connect(&machine, cx),
        }
    }

    /// The line over the projects of a computer.
    pub(super) fn render_place(list: &Entity<Self>, machine: &Machine, state: &CellState, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme();
        let name = div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(machine_name(machine));
        let standing = Standing::of(machine, cx);
        let small = small_font_size(theme.ui_font_size);
        let note = standing.note().or_else(|| (*machine != Machine::Local).then(|| "SSH".into()));
        let note = note.map(|note| div().flex_none().text_size(small).text_color(standing.color(theme)).child(note));
        let name = div().flex_1().min_w_0().flex().gap(px(8.)).child(name).children(note);
        let add = state.hovered.then(|| match machine {
            Machine::Local => {
                let on_widget = list.read(cx).frame.as_ref().map(|frame| frame.on_widget.clone())?;
                let add = ActionButton::new("add-here", general::ADD).tooltip(ADD_TEXT);
                Some(add.on_click_bounds(move |bounds, window, cx| on_widget(ToolbarWidget::AddProject, *bounds, window, cx)))
            }
            Machine::Server(_) => {
                let (add, machine) = (ActionButton::new(("add-there", state.index), general::ADD), machine.clone());
                Some(add.tooltip("Open Folder\u{2026}").on_click(move |_, window, cx| open_folder_dialog::show(Some(&machine), window, cx)))
            }
        });
        let picture = div().flex_none().child(icon(machine_icon(machine)).size(px(16.))).into_any_element();
        let content = [picture, name.into_any_element()].into_iter().chain(add.flatten().map(|add| buttons([add])));
        let line = line(state, content);
        let Machine::Server(server) = machine else { return line.into_any_element() };
        // Where it is, and what is wrong.
        let kept = servers::find(server);
        let help = HelpTooltip::new(kept.address.clone()).location(jolt_ui::help_tooltip::Alignment::Right);
        help.install_on(line, ("server-help", state.index), window, cx).into_any_element()
    }

    /// The line below a server that says what is wrong.
    pub(super) fn render_trouble(list: &Entity<Self>, machine: &Machine, state: &CellState, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (text, link) = list.read(cx).trouble_text(machine, cx)?;
        let small = small_font_size(theme.ui_font_size);
        let text = div().flex_1().min_w_0().truncate().text_color(window_theme::info_foreground(theme)).child(text);
        let link = line_end(link, theme.color_or("Link.activeForeground", 0x548AF7));
        Some(line(state, [text.into_any_element(), link]).text_size(small).into_any_element())
    }

    pub(super) fn show_server_menu(&mut self, name: Arc<str>, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let machine = Machine::Server(name.clone());
        let is_used = workers::is_used(&machine, cx) && !matches!(Standing::of(&machine, cx), Standing::Refused { .. });
        let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
        let entries = vec![
            item("open", "Open Folder\u{2026}"),
            MenuEntry::Item(MenuItem {
                enabled: servers::description(&machine, cx).is_some(),
                ..MenuItem::new("clone", "Clone Repository\u{2026}")
            }),
            item("group", super::grouping::NEW_GROUP_TEXT),
            MenuEntry::Separator,
            if is_used { item("disconnect", "Disconnect") } else { item("connect", "Connect") },
            MenuEntry::Item(MenuItem {
                enabled: Standing::of(&machine, cx) == Standing::Connected,
                ..MenuItem::new("stop", "Stop Jolt on Server\u{2026}")
            }),
            item("edit", "Edit Connection\u{2026}"),
            item("remove", "Remove from the List\u{2026}"),
        ];
        let chosen = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "open" => open_folder_dialog::show(Some(&machine), window, cx),
            "clone" => clone_dialog::show(&machine, None, window, cx),
            "group" => this.new_group(None, None, &machine, window, cx),
            "connect" => workers::connect(&machine, cx),
            "disconnect" => this.close_all_on(&machine, cx, |machine, cx| workers::disconnect(&machine, cx)),
            "stop" => Self::ask_to_stop(machine.clone(), window, cx),
            "edit" => connect_dialog::edit(&name, window, cx),
            "remove" => this.remove_server(&machine, window, cx),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    /// Closes the projects on a computer, whose terminals keep running, and goes on if they are.
    fn close_all_on(&self, machine: &Machine, cx: &mut App, then: impl FnOnce(Machine, &mut App) + 'static) {
        let open = self.rows.iter().map(|row| row.root.clone()).filter(|root| root.machine() == *machine).collect();
        let machine = machine.clone();
        projects_window::close_projects_then(open, projects_window::Terminals::KeepRunning, cx, move |cx| {
            let is_open = |project: &crate::OpenProject| project.root.machine() == machine;
            if !cx.try_global::<crate::OpenProjects>().is_some_and(|projects| projects.0.iter().any(is_open)) {
                then(machine, cx);
            }
        });
    }

    /// Ends the worker on a server with all terminals, once the user has confirmed that.
    fn ask_to_stop(machine: Machine, window: &Window, cx: &mut Context<Self>) {
        let listed = workers::ask_on(&machine, ListTerminals { project: None }, cx);
        cx.spawn_in(window, async move |list, cx| {
            let Some(terminals) = closing::in_time(listed, cx).await.flatten() else { return };
            list.update_in(cx, |_, window, cx| {
                let running = terminals.iter().filter(|terminal| terminal.runs_program);
                let names: Vec<_> = running.map(|terminal| closing::name(&machine, terminal, true, cx)).collect();
                let name = machine_name(&machine);
                let mut what = format!("Jolt closes the projects on {name} and terminates its terminals.");
                if !names.is_empty() {
                    what += " The following processes are currently running:";
                }
                let options = jolt_ui::alert_dialog::AlertOptions {
                    title: format!("Stop Jolt on {name}?").into(),
                    message: closing::with_list(&what, &names).into(),
                    icon: jolt_ui::alert_dialog::AlertIcon::Warning,
                    options: vec!["Stop".into(), "Cancel".into()],
                    default: 0,
                    do_not_ask: None,
                    help: None,
                };
                let list = cx.weak_entity();
                let answered = move |answer: Option<usize>, cx: &mut App| {
                    if answer == Some(0) {
                        list.update(cx, |list, cx| list.close_all_on(&machine, cx, stop)).ok();
                    }
                };
                jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Takes a server off the list, with its projects, once the user has confirmed that.
    fn remove_server(&mut self, machine: &Machine, window: &mut Window, cx: &mut Context<Self>) {
        let name = machine_name(machine);
        let options = jolt_ui::alert_dialog::AlertOptions {
            title: "Remove Server".into(),
            message: format!(
                "Remove {name} and its projects from the list? The files on the server are not deleted, and its terminals \
                 keep running."
            )
            .into(),
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
            options: vec!["Remove".into(), "Cancel".into()],
            default: 0,
            do_not_ask: None,
            help: None,
        };
        let (list, machine) = (cx.weak_entity(), machine.clone());
        let answered = move |answer: Option<usize>, cx: &mut App| {
            if answer == Some(0) {
                list.update(cx, |list, cx| list.close_all_on(&machine, cx, forget)).ok();
            }
        };
        jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
    }
}

/// Forgets a server whose projects are closed.
fn forget(machine: Machine, cx: &mut App) {
    let Machine::Server(name) = &machine else { return };
    workers::disconnect(&machine, cx);
    let mut groups = crate::groups::Groups::load();
    groups.remove_machine(&machine);
    groups.store();
    let recent = jolt_settings::recent_projects::recent_projects().into_iter().map(|recent| recent.path);
    for root in recent.chain(crate::pinned::pinned()).filter(|root| root.machine() == machine) {
        crate::pinned::set_pinned(&root, false);
        jolt_settings::recent_projects::remove(&root);
    }
    jolt_settings::servers::remove(name);
    servers::changed(cx);
}

/// Ends the worker of a server without projects.
fn stop(machine: Machine, cx: &mut App) {
    let stopped = workers::ask_on(&machine, StopWorker {}, cx);
    cx.spawn(async move |cx| {
        if closing::in_time(stopped, cx).await.flatten().is_none() {
            log::warn!("the worker on {} may still run", machine_name(&machine));
        }
        cx.update(|cx| workers::disconnect(&machine, cx));
    })
    .detach();
}
