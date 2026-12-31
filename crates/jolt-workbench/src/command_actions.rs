// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, with a file's language servers in place of its PSI:
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/DirectIntentionCommandProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/PreviewUtils.kt

//! What a file's language servers can do with the code before what is typed for a command.
//!
//! They are asked as if that weren't there ([`Client::suppose`]), and once it is gone they are asked again, for the action of
//! the same title.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use gpui::{App, BackgroundExecutor, Task, WeakEntity, Window};
use jolt_editor::{ChangedText, CommandProvider, CommandRequest, ContextAction, Document, FoundCommand, Severity};
use jolt_lsp::{Action, Client};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::language_servers::LanguageServers;
use crate::refactoring::by_actions;

/// How often to try to ask, and how long to wait for a server that is busy with other questions.
const TRIES: usize = 60;
const PAUSE: Duration = Duration::from_millis(50);

const EXTRACTIONS: [&str; 4] = ["IntroduceVariable", "IntroduceConstant", "IntroduceField", "ExtractMethod"];

/// The commands of a file's editors.
pub(crate) struct Commands {
    pub servers: WeakEntity<LanguageServers>,
    pub path: MachinePathBuf,
}

/// What a server is to see in place of its text, which has more characters at `start`.
#[derive(Clone)]
struct Supposed {
    text: Arc<Document>,
    start: usize,
}

impl Supposed {
    /// The characters that `now` has beyond the text.
    fn added(&self, now: &ropey::Rope) -> Option<Range<usize>> {
        let text = self.text.rope();
        let added = self.start..self.start + now.len_chars().checked_sub(text.len_chars())?;
        let is_same = self.start <= text.len_chars()
            && now.slice(..self.start) == text.slice(..self.start)
            && now.slice(added.end..) == text.slice(self.start..);
        is_same.then_some(added)
    }

    /// Asks a server about it, again if other questions interrupt that.
    async fn ask<T>(
        &self,
        client: &Client,
        path: &MachinePath,
        executor: &BackgroundExecutor,
        question: impl AsyncFn(&Client) -> T,
    ) -> Option<T> {
        for _ in 0..TRIES {
            let added = self.added(&client.text(path)?)?;
            if let Some(supposition) = client.suppose(path, added) {
                let answer = question(supposition.client()).await;
                if supposition.holds() {
                    return Some(answer);
                }
            }
            executor.timer(PAUSE).await;
        }
        None
    }
}

/// The fixes of the errors in the places' lines and of other problems at the places, and what else can be done there.
async fn actions_at(client: &Client, path: &MachinePath, places: &[usize]) -> Vec<(Option<Severity>, Action)> {
    let Some(text) = client.text(path) else { return Vec::new() };
    let line = |offset: usize| text.char_to_line(offset.min(text.len_chars()));
    let mut fixes = Vec::new();
    for diagnostic in client.diagnostics(path) {
        let severity = crate::diagnostics::editor_diagnostic(diagnostic.clone()).severity;
        let range = &diagnostic.range;
        let is_at =
            |place: &usize| (range.start..=range.end).contains(place) || severity == Severity::Error && line(range.start) == line(*place);
        if places.iter().any(is_at) {
            fixes.extend(client.quick_fixes(path, &diagnostic).map(|asked| async move { (severity, asked.await) }));
        }
    }
    // Those of problems that the server hasn't told of yet, as they are only in this text.
    let others = places.iter().filter_map(|place| client.actions_of(path, *place..*place, &["quickfix"]));
    let intentions = places.iter().filter_map(|place| client.intentions(path, *place..*place));
    let (fixes, others, intentions) = futures::join!(join_all(fixes), join_all(others), join_all(intentions));
    let mut known = HashSet::new();
    let fixes = fixes.into_iter().flat_map(|(severity, actions)| actions.into_iter().map(move |action| (Some(severity), action)));
    let others = others.into_iter().flatten().flat_map(|found| found.actions).map(|action| (Some(Severity::Error), action));
    // What is for the whole file has commands of its own.
    let is_for_place = |action: &Action| !client.is_of_kind(action, "source");
    let intentions = intentions.into_iter().flatten().filter(is_for_place).map(|action| (None, action));
    fixes.chain(others).chain(intentions).filter(|(_, action)| known.insert(action.title.clone())).collect()
}

/// The refactorings that a server can do, with what is to be selected for them.
async fn refactorings_of(client: &Client, path: &MachinePath, request: &CommandRequest) -> Vec<(&'static str, Range<usize>)> {
    let ranges = request.expression.iter().chain(&request.flow);
    let extractions = ranges.map(|range| async {
        let found = client.actions_of(path, range.clone(), &["refactor.extract"])?.await.ok()?.actions;
        let can = |id: &&str| {
            // The first kinds are the refactoring's own, the others what a language has in their place.
            let kinds = by_actions(id).and_then(|by| by.kinds.first().copied()).unwrap_or_default();
            found.iter().any(|action| kinds.iter().any(|kind| client.is_of_kind(action, kind)))
        };
        Some(EXTRACTIONS.into_iter().filter(can).map(|id| (id, range.clone())).collect::<Vec<_>>())
    });
    let inlining = async {
        let name = request.name.clone()?;
        let found = client.actions_of(path, name.start..name.start, &["refactor.inline"])?.await.ok()?;
        (!found.actions.is_empty()).then_some(("Inline", name))
    };
    let (extractions, inlining) = futures::join!(join_all(extractions), inlining);
    let mut known = HashSet::new();
    extractions.into_iter().flatten().flatten().chain(inlining).filter(|(id, _)| known.insert(*id)).collect()
}

impl Commands {
    fn clients(&self, cx: &App) -> Vec<(usize, Client)> {
        let servers = self.servers.upgrade();
        servers.map_or(Vec::new(), |servers| servers.read(cx).runs_of(&self.path).map(|(run, client)| (run, client.clone())).collect())
    }

    /// A server's action as a command.
    fn command(
        &self,
        (run, client): (usize, Client),
        supposed: Supposed,
        places: Rc<[usize]>,
        fixes: Option<Severity>,
        title: String,
    ) -> ContextAction {
        let (servers, path) = (self.servers.clone(), self.path.clone());
        let changed: ChangedText = {
            let (client, path, places, title) = (client.clone(), path.clone(), places.clone(), title.clone());
            Rc::new(move |cx| {
                let (client, supposed, path, places, title) =
                    (client.clone(), supposed.clone(), path.clone(), places.clone(), title.clone());
                let executor = cx.background_executor().clone();
                cx.spawn(async move |_| {
                    let changed = async |client: &Client| {
                        let found = actions_at(client, &path, &places).await;
                        let action = found.into_iter().find(|(_, action)| action.title == title)?.1;
                        client.changed_text(action, &path, jolt_editor::plain_text).await
                    };
                    supposed.ask(&client, &path, &executor, changed).await?
                })
            })
        };
        let text = title.clone();
        let run = move |window: &mut Window, cx: &mut App| {
            let (servers, client, path, places, title) = (servers.clone(), client.clone(), path.clone(), places.clone(), title.clone());
            window
                .spawn(cx, async move |cx| {
                    let version = client.version(&path);
                    let found = actions_at(&client, &path, &places).await;
                    let Some((_, action)) = found.into_iter().find(|(_, action)| action.title == title) else {
                        return log::warn!("{client}: no \"{title}\" any more");
                    };
                    cx.update(|window, cx| {
                        servers.update(cx, |servers, cx| servers.run_action(run, action, &path, version, window, cx)).ok();
                    })
                    .ok();
                })
                .detach();
        };
        ContextAction { fixes, changed: Some(changed), ..ContextAction::new(text, run) }
    }
}

impl CommandProvider for Commands {
    fn find(&self, request: CommandRequest, cx: &mut App) -> Option<Task<Vec<FoundCommand>>> {
        let clients = self.clients(cx);
        if clients.is_empty() {
            return None;
        }
        let (this, executor) = (Self { servers: self.servers.clone(), path: self.path.clone() }, cx.background_executor().clone());
        let supposed = Supposed { text: request.text.clone(), start: request.start };
        Some(cx.spawn(async move |_| {
            let asked = clients.iter().map(|(_, client)| {
                supposed.ask(client, &this.path, &executor, async |client| {
                    futures::join!(actions_at(client, &this.path, &request.places), refactorings_of(client, &this.path, &request))
                })
            });
            let answers = join_all(asked).await;
            let places: Rc<[usize]> = request.places.as_slice().into();
            let (mut commands, mut known) = (Vec::new(), HashSet::new());
            for ((run, client), answer) in clients.iter().zip(answers) {
                let Some((actions, refactorings)) = answer else { continue };
                // What a refactoring does isn't an intention, too.
                let kinds: Vec<_> = refactorings.iter().filter_map(|(id, _)| by_actions(id)).flat_map(|by| by.kinds.concat()).collect();
                let is_other = |action: &Action| !kinds.iter().any(|kind| client.is_of_kind(action, kind));
                for (fixes, action) in actions.into_iter().filter(|(_, action)| is_other(action)) {
                    if known.insert(action.title.clone()) {
                        let command = this.command((*run, client.clone()), supposed.clone(), places.clone(), fixes, action.title);
                        commands.push(FoundCommand::Action(command));
                    }
                }
                let refactorings = refactorings.into_iter().filter(|(id, _)| known.insert((*id).to_owned()));
                commands.extend(refactorings.map(|(id, range)| FoundCommand::Refactoring(id, range)));
            }
            commands
        }))
    }

    fn formats_parts(&self, cx: &App) -> bool {
        self.clients(cx).iter().any(|(_, client)| client.formats_ranges())
    }

    fn formatted(&self, text: Arc<Document>, start: usize, range: Range<usize>, cx: &mut App) -> Option<Task<Option<String>>> {
        let clients = self.clients(cx);
        let range = clients.iter().any(|(_, client)| client.formats_ranges()).then_some(range);
        let can = |client: &Client| if range.is_some() { client.formats_ranges() } else { client.formats() };
        let client = clients.into_iter().map(|(_, client)| client).find(can)?;
        let (path, executor, indents) = (self.path.clone(), cx.background_executor().clone(), text.indent_style());
        let supposed = Supposed { text, start };
        Some(cx.spawn(async move |_| {
            let formatted = async |client: &Client| client.formatted_text(&path, range.clone(), indents)?.await;
            supposed.ask(&client, &path, &executor, formatted).await?
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_is_found_again() {
        let supposed = Supposed { text: Arc::new(Document::from_text("a.b;\n")), start: 3 };
        let added = |text: &str| supposed.added(&text.into());
        assert_eq!(added("a.b..re;\n"), Some(3..7));
        assert_eq!(added("a.b;\n"), Some(3..3));
        assert_eq!(added("a.c..;\n"), None);
        assert_eq!(added("a.b..;\nc"), None);
        assert_eq!(added("a."), None);
    }
}
