//! Connecting to a server over SSH: where it is, and what `ssh` asks while it logs in. Jolt's own.
//!
//! The questions of a server that Jolt connects to by itself have a dialog with nothing else.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div, px, size,
};
use jolt_remote::{NamedHost, Question, QuestionKind};
use jolt_settings::servers::KeptServer;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::dialog::{self, DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};
use jolt_ui::fonts::small_font_size;
use jolt_ui::form::BorderedField;
use jolt_ui::jb_list::{JbList, ListSelectionChanged, RowDoubleClicked};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::Machine;

use crate::project_sidebar::{error_foreground, machine_icon};
use crate::workers::servers::{self, Problem, Standing};
use crate::{projects_window, workers};

const WIDTH: f32 = 480.;
/// What is in it.
const INNER: f32 = WIDTH - 2. * INSET_X;
const HEIGHT: f32 = 252.;
/// The same of a question on its own.
const QUESTION_HEIGHT: f32 = 132.;
/// `IntelliJSpacingConfiguration.verticalComponentGap`, below a component and above the next one.
const GAP: f32 = 12.;
const LINE_GAP: f32 = 6.;
const LABEL_WIDTH: f32 = 40.;
/// A text field's focus room (`Cell::field`).
const FOCUS: f32 = 3.;
const ROW_HEIGHT: f32 = 24.;
/// The button that goes on.
const GO: usize = 1;

enum Step {
    Form,
    Connecting,
    Asked(Question),
}

struct ConnectDialog {
    /// The server that is changed, or that something is asked for.
    server: Option<KeptServer>,
    /// Whether it only has the question.
    is_alone: bool,
    step: Step,
    /// What `ssh` wants the user to do.
    notice: Option<SharedString>,
    address: Entity<TextField>,
    /// The hosts of the SSH configuration that aren't in the list yet.
    hosts: Vec<NamedHost>,
    list: Entity<JbList>,
    passes_agent_on: bool,
    agent_box: FocusHandle,
    /// The answer that is typed.
    answer: Entity<TextField>,
    error: Option<SharedString>,
    /// Has the focus while nothing else can, so that the keys of the buttons work.
    focus: FocusHandle,
    is_done: bool,
}

/// What `ssh` says of a key that it doesn't know.
#[derive(Debug, PartialEq)]
struct HostKey {
    /// The host, with its address if that is another text.
    host: String,
    kind: String,
    fingerprint: String,
}

impl HostKey {
    /// From `The authenticity of host 'box (10.0.0.2)' can't be established.` and `ED25519 key fingerprint is SHA256:….`.
    fn of(text: &str) -> Option<Self> {
        let host = text.split_once("The authenticity of host '")?.1.split_once("' can't be established")?.0;
        // An address that was typed is there twice.
        let host = host.split_once(" (").filter(|(name, address)| address.trim_end_matches(')') == *name).map_or(host, |(name, _)| name);
        let (kind, fingerprint) = text.lines().find_map(|line| line.split_once(" key fingerprint is"))?;
        // Newer versions have a colon there, older ones a period at the end.
        let fingerprint = fingerprint.trim_start_matches(':').trim().trim_end_matches('.');
        Some(Self { host: host.to_owned(), kind: kind.trim().to_owned(), fingerprint: fingerprint.to_owned() })
    }
}

/// The server that a typed address is of: `host`, `user@host` or either with `:port`.
fn typed_server(text: &str) -> Option<KeptServer> {
    let text = text.trim();
    let text = text.strip_prefix("ssh ").unwrap_or(text).trim();
    let text = text.strip_prefix("ssh://").unwrap_or(text).trim_end_matches('/');
    // More than one is in an address of IPv6.
    let (address, port) = match text.rsplit_once(':') {
        Some((address, port)) if !address.contains(':') || address.ends_with(']') => (address, Some(port.parse().ok()?)),
        _ => (text, None),
    };
    let (user, host) = address.split_once('@').map_or((None, address), |(user, host)| (Some(user), host));
    let is_part =
        |part: &str| !part.is_empty() && !part.starts_with('-') && !part.contains(|c: char| c.is_control() || " /\\\"'@".contains(c));
    (is_part(host) && user.is_none_or(is_part)).then(|| KeptServer {
        name: host.trim_matches(['[', ']']).to_owned(),
        address: address.replace(['[', ']'], ""),
        port,
        passes_agent_on: false,
    })
}

/// As the user would type it.
fn address_text(server: &KeptServer) -> String {
    match server.port {
        Some(port) => format!("{}:{port}", server.address),
        None => server.address.clone(),
    }
}

/// Asks for a server, and connects to it.
pub(crate) fn show(window: &mut Window, cx: &mut App) {
    open(None, window, cx);
}

/// Changes where a server is.
pub(crate) fn edit(name: &str, window: &mut Window, cx: &mut App) {
    open(Some(servers::find(name)), window, cx);
}

fn open(edited: Option<KeptServer>, window: &mut Window, cx: &mut App) {
    if dialog::has_modal(cx) {
        return;
    }
    let is_new = edited.is_none();
    let content = cx.new(|cx| ConnectDialog::new(edited, None, cx));
    let title = if is_new { "Connect to a Machine" } else { "Edit Connection" };
    show_dialog(content, title.into(), HEIGHT, window, cx);
}

/// Shows what `ssh` asks of a server that no dialog connects to.
pub(crate) fn show_questions(cx: &mut App) {
    let Some((name, question)) = servers::next_question(None, cx) else { return };
    projects_window::with_window(cx, move |_, window, cx| {
        if !servers::is_logging_in(&name, cx) {
            return;
        }
        let content = cx.new(|cx| ConnectDialog::new(Some(servers::find(&name)), Some(question), cx));
        show_dialog(content, format!("Connect to {name}").into(), QUESTION_HEIGHT, window, cx);
    });
}

fn show_dialog(content: Entity<ConnectDialog>, title: SharedString, height: f32, window: &mut Window, cx: &mut App) {
    let focus = content.read(cx).focus_now(cx);
    let (text, enabled, closes) = (content.downgrade(), content.downgrade(), content.clone());
    let options = DialogOptions {
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default("Connect")
                .label_when(move |cx| text.upgrade().map(|dialog| dialog.read(cx).button_text()).unwrap_or_default())
                .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).goes_on(cx))),
        ],
        focus: Some(focus),
        resizable: false,
        before_close: Some(Rc::new(move |result, window, cx| {
            closes.update(cx, |dialog, cx| {
                if result == DialogResult::Button(GO) {
                    dialog.go_on(window, cx)
                } else {
                    dialog.cancel(cx)
                }
                dialog.is_done
            })
        })),
        ..DialogOptions::new(title, content, size(INNER, height))
    };
    DialogWrapper::open(options, window, |_, cx| cx.defer(show_questions), cx);
}

impl ConnectDialog {
    fn new(server: Option<KeptServer>, question: Option<Question>, cx: &mut Context<Self>) -> Self {
        let address = cx.new(TextField::new);
        cx.subscribe(&address, |this, _, _: &TextFieldEvent, cx| {
            this.error = None;
            cx.notify();
        })
        .detach();
        address.update(cx, |address, cx| {
            address.set_empty_text("user@host, or a name from ~/.ssh/config");
            if let Some(server) = &server {
                address.set_text(&address_text(server), cx);
                address.select_all(cx);
            }
        });
        let is_alone = question.is_some();
        let listed: Vec<_> = jolt_settings::servers::all().into_iter().map(|server| server.address).collect();
        let hosts = if is_alone { Vec::new() } else { jolt_remote::named_hosts() };
        let hosts: Vec<_> = hosts
            .into_iter()
            // `git` is the user of hosts that only have repositories.
            .filter(|host| !listed.contains(&host.name) && host.user.as_deref() != Some("git"))
            .collect();
        let list = Self::new_list(hosts.clone(), cx);
        cx.subscribe(&list, |this, _, event: &ListSelectionChanged, cx| {
            let Some(host) = event.0.and_then(|row| this.hosts.get(row)) else { return };
            this.address.update(cx, |address, cx| address.set_text(&host.name, cx));
        })
        .detach();
        cx.observe_global::<servers::Servers>(Self::update).detach();
        let mut this = Self {
            passes_agent_on: server.as_ref().is_some_and(|server| server.passes_agent_on),
            server,
            is_alone,
            step: if is_alone { Step::Connecting } else { Step::Form },
            notice: None,
            address,
            hosts,
            list,
            agent_box: cx.focus_handle().tab_stop(true),
            answer: cx.new(TextField::new),
            error: None,
            focus: cx.focus_handle(),
            is_done: false,
        };
        if let Some(question) = question {
            this.ask(question, cx);
        }
        this
    }

    fn new_list(hosts: Vec<NamedHost>, cx: &mut Context<Self>) -> Entity<JbList> {
        let list = cx.new(|cx| {
            let names: Vec<_> = hosts.iter().map(|host| host.name.clone()).collect();
            let renderer = move |row: &jolt_ui::jb_list::ListRow, _: &mut Window, cx: &mut App| {
                let Some(host) = hosts.get(row.row) else { return jolt_ui::tree::paint_nothing() };
                let muted = window_theme::info_foreground(cx.theme());
                let place = host.host.as_deref().unwrap_or(&host.name);
                let place = host.user.as_ref().map_or_else(|| place.to_owned(), |user| format!("{user}@{place}"));
                let place = (place != host.name).then_some(place);
                let line = div().size_full().flex().items_center().gap(px(LINE_GAP)).line_height(px(ROW_HEIGHT)).px(px(LINE_GAP));
                let line = line.child(icon(machine_icon(&Machine::Server(host.name.as_str().into()))).size(px(16.)));
                let line = line.child(div().flex_none().child(host.name.clone()));
                let line = line.children(place.map(|place| div().min_w_0().truncate().text_color(muted).child(place)));
                jolt_ui::tree::paint_once(line.into_any_element())
            };
            JbList::new(names.len(), ROW_HEIGHT, renderer, cx)
                .with_default_border()
                .with_speed_search(move |row| names.get(row).cloned().unwrap_or_default())
                .empty_text("No other hosts in ~/.ssh/config")
        });
        cx.subscribe(&list, |this, _, _: &RowDoubleClicked, cx| {
            this.connect(cx);
        })
        .detach();
        list
    }

    /// The computer that it connects to.
    fn machine(&self) -> Option<Machine> {
        Some(Machine::Server(self.server.as_ref()?.name.as_str().into()))
    }

    fn takes_text(&self) -> bool {
        matches!(&self.step, Step::Asked(question) if matches!(question.kind, QuestionKind::Password | QuestionKind::Other))
    }

    /// What has the focus as the step begins.
    fn focus_now(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Form => self.address.focus_handle(cx),
            _ if self.takes_text() => self.answer.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }

    fn take_focus(&self, cx: &mut Context<Self>) {
        let focus = self.focus_now(cx);
        self.in_window(cx, move |window, cx| window.focus(&focus, cx));
    }

    fn button_text(&self) -> SharedString {
        match &self.step {
            Step::Asked(question) if question.kind == QuestionKind::HostKey => "Trust and Connect".into(),
            Step::Asked(question) if question.kind == QuestionKind::Confirmation => "Allow".into(),
            Step::Form if self.server.is_some() => "Save".into(),
            _ => "Connect".into(),
        }
    }

    fn goes_on(&self, cx: &App) -> bool {
        match self.step {
            Step::Form => typed_server(self.address.read(cx).text()).is_some(),
            Step::Connecting => false,
            Step::Asked(_) => true,
        }
    }

    /// Does what the button at the end says.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.step, Step::Connecting) {
            Step::Form if self.server.is_some() => self.save(cx),
            Step::Form => {
                self.step = Step::Form;
                self.connect(cx);
            }
            Step::Connecting => {}
            Step::Asked(question) => {
                let answer = match question.kind {
                    QuestionKind::HostKey | QuestionKind::Confirmation => "yes".to_owned(),
                    _ => self.answer.read(cx).text().to_owned(),
                };
                question.answer(Some(answer));
                self.is_done = self.is_alone;
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Form;
        let (Some(server), Some(typed)) = (&self.server, typed_server(self.address.read(cx).text())) else { return };
        let changed = KeptServer { name: server.name.clone(), passes_agent_on: self.passes_agent_on, ..typed };
        self.is_done = true;
        cx.defer(move |cx| servers::change_server(changed, cx));
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(mut server) = typed_server(self.address.read(cx).text()).filter(|_| matches!(self.step, Step::Form)) else { return };
        server.passes_agent_on = self.passes_agent_on;
        let listed = jolt_settings::servers::all();
        if listed.iter().any(|kept| (&kept.address, kept.port) == (&server.address, server.port)) {
            self.error = Some(format!("{} is in the list", address_text(&server)).into());
            return cx.notify();
        }
        // Another user or port of the same host.
        if listed.iter().any(|kept| kept.name == server.name) {
            server.name = address_text(&server);
        }
        self.server = Some(server.clone());
        (self.step, self.error, self.notice) = (Step::Connecting, None, None);
        cx.defer(move |cx| servers::try_server(server, cx));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        // A question that is dropped cancels the login.
        let step = std::mem::replace(&mut self.step, Step::Connecting);
        self.is_done = true;
        let machine = self.machine().filter(|_| self.is_alone && self.notice.is_some());
        let is_trying = !self.is_alone && !matches!(step, Step::Form);
        cx.defer(move |cx| {
            drop(step);
            if is_trying {
                servers::stop_trying(cx);
            }
            if let Some(machine) = machine {
                workers::disconnect(&machine, cx);
            }
        });
    }

    fn ask(&mut self, question: Question, cx: &mut Context<Self>) {
        if question.kind == QuestionKind::Notice {
            // `ssh` goes on by itself.
            self.notice = Some(question.text.trim().to_owned().into());
        } else {
            let is_password = question.kind == QuestionKind::Password;
            self.answer = cx.new(|cx| if is_password { TextField::password(cx) } else { TextField::new(cx) });
            self.step = Step::Asked(question);
        }
        cx.notify();
    }

    /// The connection stands differently, or `ssh` asks something.
    fn update(&mut self, cx: &mut Context<Self>) {
        let (Some(machine), false) = (self.machine(), matches!(self.step, Step::Form) || self.is_done) else { return };
        let Machine::Server(name) = &machine else { return };
        if self.is_alone {
            if !servers::is_logging_in(name, cx) {
                self.close(cx);
            }
            return;
        }
        if let Some((_, question)) = servers::next_question(Some(name), cx) {
            self.ask(question, cx);
            self.take_focus(cx);
        } else if let Some(failure) = servers::failure(name, cx) {
            let server = self.server.take().unwrap_or_default();
            let cancelled = matches!(failure, jolt_remote::Failure::Stopped);
            self.error = (!cancelled).then(|| Problem::of(&failure, &server).text);
            (self.step, self.notice) = (Step::Form, None);
            self.take_focus(cx);
            cx.defer(servers::stop_trying);
        } else if Standing::of(&machine, cx) == Standing::Connected {
            self.close(cx);
            cx.defer(move |cx| projects_window::show_home(machine, cx));
        } else if matches!(self.step, Step::Asked(_)) && !servers::is_logging_in(name, cx) {
            self.step = Step::Connecting;
        }
        cx.notify();
    }

    fn in_window(&self, cx: &mut Context<Self>, act: impl FnOnce(&mut Window, &mut App) + 'static) {
        if let Some(window) = DialogWrapper::window_of(cx.entity_id(), cx) {
            cx.defer(move |cx| _ = window.update(cx, |_, window, cx| act(window, cx)));
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_done = true;
        self.in_window(cx, |window, cx| DialogWrapper::close_window(DialogResult::Left(0), window, cx));
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (small, muted) = (small_font_size(theme.ui_font_size), window_theme::info_foreground(theme));
        let error_color = error_foreground(theme);
        let field_width = INNER - LABEL_WIDTH + 2. * FOCUS;
        let is_open = matches!(self.step, Step::Form);
        let field = div()
            .flex()
            .items_center()
            .child(div().w(px(LABEL_WIDTH - FOCUS)).child("Host:"))
            .child(div().flex_none().w(px(field_width)).child(BorderedField::new(self.address.clone(), field_width)));
        let this = cx.weak_entity();
        let agent = CheckBox::new("agent", "Forward the SSH agent", self.passes_agent_on).focus_handle(self.agent_box.clone()).on_toggle(
            move |checked, _, cx| {
                this.update(cx, |this, cx| {
                    this.passes_agent_on = checked;
                    cx.notify();
                })
                .ok();
            },
        );
        let agent = div().ml(px(LABEL_WIDTH - checkbox::INSETS.1)).child(agent);
        let is_new = self.server.is_none() || !is_open;
        let list = is_new.then(|| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(LINE_GAP))
                .child(div().text_size(small).text_color(muted).child("In ~/.ssh/config"))
                .child(div().flex_1().min_h_0().child(self.list.clone()))
        });
        let line = |path: Option<&'static str>, text: SharedString, color| {
            let line = div().flex().items_start().gap(px(LINE_GAP)).text_color(color);
            let line = line.children(path.map(|path| div().flex_none().child(icon(path).size(px(16.)))));
            line.child(div().flex_1().min_w_0().child(text))
        };
        let note = match (&self.error, is_open) {
            (Some(error), _) => line(Some("expui/status/error.svg"), error.clone(), error_color),
            (None, false) => line(None, self.waiting_text(cx), muted),
            (None, true) => line(None, "Signs in as ssh does, with the keys and settings in ~/.ssh.".into(), muted).text_size(small),
        };
        let form = div().size_full().flex().flex_col().gap(px(LINE_GAP));
        form.child(field).child(agent).children(list).child(note.pt(px(LINE_GAP))).into_any_element()
    }

    /// What it waits for.
    fn waiting_text(&self, cx: &App) -> SharedString {
        let note = self.machine().and_then(|machine| match Standing::of(&machine, cx) {
            Standing::Connecting { sent: Some(sent) } => Some(format!("Installing Jolt\u{2019}s worker\u{2026} {sent} %")),
            _ => None,
        });
        let connecting = || format!("Connecting to {}\u{2026}", self.server.as_ref().map(address_text).unwrap_or_default());
        self.notice.clone().unwrap_or_else(|| note.unwrap_or_else(connecting).into())
    }

    fn render_question(&self, question: &Question, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (small, muted) = (small_font_size(theme.ui_font_size), window_theme::info_foreground(theme));
        let name = self.server.as_ref().map(|server| server.name.clone()).unwrap_or_default();
        let key = (question.kind == QuestionKind::HostKey).then(|| HostKey::of(&question.text)).flatten();
        let parts = div().flex_1().min_w_0().flex().flex_col().gap(px(GAP));
        let title = |text: String| div().font_weight(FontWeight::BOLD).child(text);
        let parts = match (key, question.kind) {
            (Some(key), _) => parts
                .child(title(format!("Is this the key of {name}?")))
                .child("First connection to this host. The key is saved in ~/.ssh/known_hosts after you confirm it.")
                .child(div().font(theme.editor_font()).child(key.fingerprint))
                .child(div().text_size(small).text_color(muted).child(format!("{}, from {}", key.kind, key.host))),
            (None, QuestionKind::Password | QuestionKind::Other) => {
                let width = INNER - ICON - GAP + FOCUS;
                parts
                    .child(div().child(question.text.trim().to_owned()))
                    .child(div().ml(px(-FOCUS)).child(BorderedField::new(self.answer.clone(), width + FOCUS)))
            }
            (None, _) => parts.child(div().child(question.text.trim().to_owned())),
        };
        const ICON: f32 = 32.;
        div()
            .size_full()
            .flex()
            .gap(px(GAP))
            .child(div().flex_none().child(icon("expui/general/questionDialog.svg").size(px(ICON))))
            .child(parts)
            .into_any_element()
    }
}

impl Render for ConnectDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let frame = div()
            .size_full()
            .track_focus(&self.focus)
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(window_theme::foreground(theme));
        let content = match &self.step {
            Step::Asked(question) => self.render_question(question, cx),
            _ if self.is_alone => {
                div().text_color(window_theme::info_foreground(cx.theme())).child(self.waiting_text(cx)).into_any_element()
            }
            _ => self.render_form(cx),
        };
        frame.child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_as_they_are_typed() {
        let of = |text: &str| typed_server(text).map(|server| (server.name, server.address, server.port));
        let server = |name: &str, address: &str, port| Some((name.to_owned(), address.to_owned(), port));
        assert_eq!(of(" build "), server("build", "build", None));
        assert_eq!(of("ssh dana@box.lan"), server("box.lan", "dana@box.lan", None));
        assert_eq!(of("ssh://dana@box.lan:2222/"), server("box.lan", "dana@box.lan", Some(2222)));
        assert_eq!(of("dana@[fe80::1]:22"), server("fe80::1", "dana@fe80::1", Some(22)));
        assert_eq!(of("fe80::1"), server("fe80::1", "fe80::1", None));
        for wrong in ["", "-oProxyCommand=x", "dana@", "@box", "a b", "box:port", "dana@-x", "box/folder"] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn what_ssh_says_of_a_key() {
        let text = "The authenticity of host 'box (10.0.0.2)' can't be established.\nED25519 key fingerprint is SHA256:abc/+x.\n\
                    This key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let key = HostKey { host: "box (10.0.0.2)".into(), kind: "ED25519".into(), fingerprint: "SHA256:abc/+x".into() };
        assert_eq!(HostKey::of(text), Some(key));
        let text = "The authenticity of host '10.0.0.2 (10.0.0.2)' can't be established.\nED25519 key fingerprint is: SHA256:abc/+x\n";
        let key = HostKey { host: "10.0.0.2".into(), kind: "ED25519".into(), fingerprint: "SHA256:abc/+x".into() };
        assert_eq!(HostKey::of(text), Some(key));
        assert_eq!(HostKey::of("Are you sure?"), None);
    }
}
