// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/execution/TerminateRemoteProcessDialog.java
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/toolwindow/impl/TerminalProcessesClosingNotifier.kt

//! What happens to terminals when their projects are closed or Jolt quits. It depends on the time limit that the worker gave a terminal
//! ([`TerminalInfo::limit_seconds`]): one with a limit ends with its project, one without keeps running unless the user ends it.

use std::time::Duration;

use futures::FutureExt as _;
use futures::future::{Either, join_all, select};
use gpui::{AnyWindowHandle, App, AsyncApp, SharedString, Task};
use jolt_protocol::{ListTerminals, StopTerminal, TerminalInfo};
use jolt_settings::{GeneralOptions, ProcessClosing};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_util::strings::shorten_text_with_ellipsis;

use crate::workers::servers::Standing;
use crate::{OpenProjects, workers};

/// How long closing waits for a worker, which may have no connection.
const ANSWERS_WITHIN: Duration = Duration::from_secs(2);

const LONGEST_COMMAND: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Closing {
    Project,
    /// Terminals without a time limit keep running without a question.
    Jolt,
}

/// The terminals that end with their projects.
#[derive(Default)]
pub(crate) struct Ending(Vec<(Machine, String)>);

impl Ending {
    /// Ends the terminals. The task is complete once they have ended, but takes a few seconds at most.
    pub fn end(self, cx: &mut App) -> Task<()> {
        if self.0.is_empty() {
            return Task::ready(());
        }
        let stopping: Vec<_> = self.0.into_iter().map(|(machine, id)| workers::ask_on(&machine, StopTerminal { id }, cx)).collect();
        cx.spawn(async move |cx| _ = in_time(join_all(stopping), cx).await)
    }
}

/// The result, or `None` if it takes longer than [`ANSWERS_WITHIN`].
pub(crate) async fn in_time<T>(result: impl Future<Output = T>, cx: &AsyncApp) -> Option<T> {
    match select(result.boxed_local(), cx.background_executor().timer(ANSWERS_WITHIN).boxed_local()).await {
        Either::Left((result, _)) => Some(result),
        Either::Right(_) => None,
    }
}

/// Whether [`ask`] has something to do.
pub(crate) fn concerns(roots: &[MachinePathBuf], cx: &App) -> bool {
    roots.iter().any(|root| may_have_terminals(root, cx))
}

fn may_have_terminals(root: &MachinePath, cx: &App) -> bool {
    let machine = root.machine();
    let is_connected = machine == Machine::Local || matches!(Standing::of(&machine, cx), Standing::Connected);
    let project = OpenProjects::at(root, cx).and_then(|project| project.workbench.upgrade());
    is_connected && workers::is_used(&machine, cx) && project.is_none_or(|project| !project.read(cx).terminals.read(cx).has_none())
}

/// Asks before running programs are terminated. `then` gets the terminals that end with the projects, or `None` if the user cancels.
pub(crate) fn ask(
    roots: Vec<MachinePathBuf>,
    closing: Closing,
    frame: AnyWindowHandle,
    cx: &mut App,
    then: impl FnOnce(Option<Ending>, &mut App) + 'static,
) {
    let roots: Vec<_> = roots.into_iter().filter(|root| may_have_terminals(root, cx)).collect();
    let machines = workers::by_machine(roots.iter().cloned());
    let listing = machines.keys().map(|machine| {
        let listed = workers::ask_on(machine, ListTerminals { project: None }, cx);
        let machine = machine.clone();
        async move { listed.await.unwrap_or_default().into_iter().map(|terminal| (machine.clone(), terminal)).collect::<Vec<_>>() }
    });
    let listing: Vec<_> = listing.collect();
    cx.spawn(async move |cx| {
        let listing = listing.into_iter().map(|listed| in_time(listed, cx));
        let mut terminals: Vec<_> = join_all(listing).await.into_iter().flatten().flatten().collect();
        let is_of = |root: &MachinePathBuf, machine: &Machine, terminal: &TerminalInfo| {
            root.machine() == *machine && root.on_machine() == terminal.project
        };
        terminals.retain(|(machine, terminal)| roots.iter().any(|root| is_of(root, machine, terminal)));
        if closing == Closing::Jolt {
            terminals.retain(|(_, terminal)| terminal.limit_seconds.is_some());
        }
        cx.update(|cx| {
            let ending = |ends: &dyn Fn(&TerminalInfo) -> bool| {
                let ending = terminals.iter().filter(|(_, terminal)| ends(terminal));
                Some(Ending(ending.map(|(machine, terminal)| (machine.clone(), terminal.id.clone())).collect()))
            };
            let (all, limited) = (ending(&|_| true), ending(&|terminal| terminal.limit_seconds.is_some()));
            let running: Vec<_> = terminals.iter().filter(|(_, terminal)| terminal.runs_program).collect();
            if running.is_empty() {
                return then(limited, cx);
            }
            let can_keep = running.iter().all(|(_, terminal)| terminal.limit_seconds.is_none());
            let names: Vec<_> = running.iter().map(|(machine, terminal)| name(machine, terminal, roots.len() > 1, cx)).collect();
            let answered = move |answer: Answer, cx: &mut App| match answer {
                Answer::Terminate => then(all, cx),
                Answer::Keep => then(limited, cx),
                Answer::Cancel => then(None, cx),
            };
            ask_about(&names, can_keep, frame, cx, answered);
        });
    })
    .detach();
}

/// What runs in a terminal: the command, or else the text of the terminal's tab.
pub(crate) fn name(machine: &Machine, terminal: &TerminalInfo, with_project: bool, cx: &App) -> SharedString {
    let root = MachinePathBuf::on(machine, &terminal.project);
    let command = terminal.command.trim().lines().next().map(|command| shorten_text_with_ellipsis(command, LONGEST_COMMAND, 0).into());
    let name = command.unwrap_or_else(|| {
        let shown = OpenProjects::at(&root, cx).and_then(|project| project.workbench.upgrade());
        let title = shown.and_then(|workbench| workbench.read(cx).terminals.read(cx).title_of(&terminal.id, cx));
        title.unwrap_or_else(|| {
            let known = [&terminal.name, &terminal.title].into_iter().find(|name| !name.trim().is_empty());
            known.map_or_else(|| super::default_name(machine, cx), SharedString::from)
        })
    });
    if with_project { format!("{}: {name}", crate::project_sidebar::name_of(&root)).into() } else { name }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Terminate,
    /// `Disconnect` in IntelliJ.
    Keep,
    Cancel,
}

/// `TerminateRemoteProcessDialog.show`.
pub(crate) fn ask_about(
    names: &[SharedString],
    can_keep: bool,
    frame: AnyWindowHandle,
    cx: &mut App,
    then: impl FnOnce(Answer, &mut App) + 'static,
) {
    match GeneralOptions::get(cx).process_closing {
        ProcessClosing::Ask => {}
        ProcessClosing::Disconnect if can_keep => return then(Answer::Keep, cx),
        ProcessClosing::Disconnect | ProcessClosing::Terminate => return then(Answer::Terminate, cx),
    }
    let text = |key: &str, arguments: &[&str]| ActionTexts::message("messages.LangBundle", key, arguments, cx).unwrap_or_default();
    let count = names.len().to_string();
    let message = match names {
        [name] if can_keep => format!("The '{name}' process is currently running. Do you want to terminate it or keep it running?"),
        [name] => text("terminate.process.confirmation.text", &[name]).into(),
        _ if can_keep => {
            let question = "processes are currently running. Do you want to terminate them or keep them running?";
            with_list(&format!("The {count} {question}"), names)
        }
        _ => with_list(&text("terminate.processes.confirmation.text", &[&count]), names),
    };
    let title = if names.len() == 1 { "one.process.is.running.dialog.title" } else { "processes.are.running.dialog.title" };
    let mut answers = vec![(text("button.terminate", &[]), Answer::Terminate), ("Cancel".into(), Answer::Cancel)];
    if can_keep {
        answers.insert(1, ("&Keep Running".into(), Answer::Keep));
    }
    let options = AlertOptions {
        title: text(title, &[]),
        message: message.into(),
        options: answers.iter().map(|(text, _)| text.clone()).collect(),
        // `ProcessHandler.detachIsDefault`
        default: usize::from(can_keep),
        icon: AlertIcon::Warning,
        do_not_ask: Some("Don't ask again".into()),
        help: None,
    };
    let answered = move |chosen: Option<usize>, remembers: bool, cx: &mut App| {
        let answer = chosen.map_or(Answer::Cancel, |index| answers[index].1);
        let remembered = match answer {
            Answer::Terminate => Some(ProcessClosing::Terminate),
            Answer::Keep => Some(ProcessClosing::Disconnect),
            Answer::Cancel => None,
        };
        if let Some(process_closing) = remembered.filter(|_| remembers) {
            cx.set_global(GeneralOptions { process_closing, ..GeneralOptions::get(cx) });
        }
        cx.defer(move |cx| then(answer, cx));
    };
    if let Err(error) = frame.update(cx, |_, window, cx| AlertDialog::show_checked(options, window, answered, cx)) {
        log::error!("cannot ask about running programs: {error}");
    }
}

/// The message of a dialog, with a numbered list below it.
pub(crate) fn with_list(message: &str, names: &[SharedString]) -> String {
    if names.is_empty() {
        return message.to_owned();
    }
    let items: String = names.iter().map(|name| format!("<li>{}</li>", escape_html(name))).collect();
    format!("<html><body>{message}<ol>{items}</ol></body></html>")
}
