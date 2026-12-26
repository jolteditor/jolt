//! Files that the servers are to change without an editor that shows them, as when a folder is reformatted: they are open in
//! the servers only for that long.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context};
use jolt_editor::Document;
use jolt_lsp::{Client, State};

use super::{LanguageServers, Server, ServerKey, language_id};

impl LanguageServers {
    /// Whether a server can do something to a file of the project, or may be able to: one that isn't running can't be asked.
    pub(crate) fn may_change(&self, path: &Path, can: impl Fn(&Client) -> bool, cx: &App) -> bool {
        self.lenders(path, cx).any(|server| {
            let running = self.running.iter().find(|running| running.server.key() == server.key());
            running.is_none_or(|running| running.client.state() != State::Running || can(&running.client))
        })
    }

    /// Whether a server that runs can do something to a file of the project.
    pub(crate) fn can_change(&self, path: &Path, can: impl Fn(&Client) -> bool, cx: &App) -> bool {
        self.lenders(path, cx).any(|server| {
            let mut running = self.running.iter().filter(|running| running.server.key() == server.key());
            running.any(|running| running.client.state() == State::Running && can(&running.client))
        })
    }

    /// The servers for a file, but for those that aren't there.
    fn lenders(&self, path: &Path, cx: &App) -> impl Iterator<Item = Server> {
        let is_known = path.starts_with(&self.root)
            && jolt_settings::trusted_projects::is_trusted(&self.root)
            && !self.editors.read(cx).is_excluded(path);
        self.servers.iter().copied().filter(move |server| is_known && server.supports(path) && !self.blocked.contains(&server.key()))
    }

    /// Starts the servers for some files that don't run yet, and gives all of them.
    pub(crate) fn start_for(&mut self, files: &[PathBuf], cx: &mut Context<Self>) -> Vec<ServerKey> {
        let servers = self.servers.iter().copied().filter(|server| !self.blocked.contains(&server.key()));
        let servers: Vec<_> = servers.filter(|server| files.iter().any(|path| server.supports(path))).collect();
        for server in &servers {
            self.halted.remove(&server.key());
            if !self.running.iter().any(|running| running.server.key() == server.key()) {
                self.locate(*server, cx);
            }
        }
        servers.into_iter().map(Server::key).collect()
    }

    /// One of these servers that is starting, or still reads the project: it could give wrong answers.
    pub(crate) fn busy(&self, servers: &[ServerKey]) -> Option<&'static str> {
        let name = |key: &ServerKey| self.servers.iter().find(|server| server.key() == *key).map(|server| server.server.name.as_str());
        let is_busy = |key: &&ServerKey| {
            let is_check =
                |server: Server, token: &str| server.server.check_progress.as_deref().is_some_and(|check| token.starts_with(check));
            self.pending.contains(*key)
                || self.running.iter().filter(|running| running.server.key() == **key).any(|running| {
                    running.client.state() != State::Running || running.progress.keys().any(|token| !is_check(running.server, token))
                })
        };
        servers.iter().find(is_busy).and_then(name)
    }

    /// Opens a file in its servers where it isn't yet, for [`Loans`].
    fn lend(&mut self, path: &Path, text: &Arc<Document>) {
        let mut opened = Vec::new();
        for running in &mut self.running {
            if running.client.state() != State::Running || !running.server.supports(path) || running.open.contains(path) {
                continue;
            }
            running.client.open(path, &language_id(path), text.rope());
            running.open.insert(path.to_path_buf());
            opened.push(running.run);
        }
        let lent = self.lent.entry(path.to_path_buf()).or_default();
        lent.times += 1;
        lent.opened.append(&mut opened);
    }

    /// Closes a file where it was opened for this, and gives the others its editor's text again.
    fn take_back(&mut self, path: &Path, cx: &App) {
        let Some(lent) = self.lent.get_mut(path) else { return };
        lent.times -= 1;
        if lent.times > 0 {
            return;
        }
        let opened = self.lent.remove(path).unwrap_or_default().opened;
        let editor = self.editors.read(cx).cached_editor(path);
        for running in self.running.iter_mut().filter(|running| running.open.contains(path)) {
            if opened.contains(&running.run) {
                running.client.close(path);
                running.open.remove(path);
            } else if let Some(editor) = &editor
                && let (Some(known), text) = (running.client.text(path), editor.read(cx).document())
                && known != *text.rope()
            {
                running.client.change(path, 0..known.len_chars(), &text.contents());
            }
        }
    }
}

/// A file that is lent, for one or more pieces of work.
#[derive(Default)]
pub(super) struct Lent {
    times: usize,
    /// The runs of servers that it was opened in for it.
    opened: Vec<usize>,
}

/// The files that one piece of work has lent to the servers; it gets those back that it didn't come to when it is cancelled.
#[derive(Default)]
pub(crate) struct Loans(RefCell<HashSet<PathBuf>>);

impl Loans {
    pub fn lend(&self, servers: &mut LanguageServers, path: &Path, text: &Arc<Document>) {
        if self.0.borrow_mut().insert(path.to_path_buf()) {
            servers.lend(path, text);
        }
    }

    pub fn take_back(&self, servers: &mut LanguageServers, path: &Path, cx: &App) {
        if self.0.borrow_mut().remove(path) {
            servers.take_back(path, cx);
        }
    }

    pub fn end(&self, servers: &mut LanguageServers, cx: &App) {
        self.0.take().iter().for_each(|path| servers.take_back(path, cx));
    }
}
