// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/LspClientManagerImpl.kt
// - platform/lsp-impl/src/impl/LspClientAutoRestart.kt
// - platform/lsp-impl/src/impl/documentSync/LspOpenedFilesService.kt
// - platform/lsp-impl/src/impl/LspServerNotificationsHandlerImpl.kt
// - platform/lsp-impl/src/impl/documentSync/LspDocumentSyncManager.kt
// - platform/lsp-impl/src/impl/lsWidget/LspWidgetItemsProvider.kt
// - platform/lsp-impl/src/impl/lsWidget/LspWidgetInternalServiceImpl.kt
// - platform/lsp/src/api/LspClientDescriptor.kt
// - platform/lsp/src/api/LspCrashPolicy.kt
// - platform/lsp/src/api/customization/LspCompletionCustomizer.kt
// - platform/lsp/src/api/customization/LspIntentionAction.kt
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/ShowIntentionsPass.java (getActionsToShow)

//! A project window's language servers. One starts when a file it supports opens in a trusted
//! project, and runs until the window closes. The plugins say which servers there are.

mod lending;
mod pulling;

pub(crate) use lending::Loans;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, Context, Entity, Task, Window};
use jolt_editor::{
    ActionProvider, ActionRequest, CompletionDetails, CompletionItem, CompletionList, CompletionProvider, CompletionSettings,
    ContextAction, DocumentationProvider, HighlightLevel, HoverDocumentation, Occurrence, OccurrenceProvider, ParameterInfoProvider,
    Severity,
};
use jolt_lsp::types::{CompletionItemKind, MessageType};
use jolt_lsp::{Action, Client, DocumentationLayout, Event, FileChange, Progress, ServerCommand, ServerConfig, ShownDocument, State};
use jolt_plugins::{Command, Plugin, Project, ServerSource};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};
use jolt_ui::parameter_info::{ParameterInfo, Signature};

use crate::background_processes::{BackgroundProcesses, ProcessId, Status};
use crate::editor_area::EditorArea;
use crate::read_only_status::{self, ReadonlyStatusHandler};

/// The registry's `lsp.max.clients` (`LspClientManagerImpl.MAX_LSP_CLIENTS`).
const MAX_SERVERS: usize = 10;
/// `LspCrashPolicy.DEFAULT`.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(3 * 60);
const RESTART_DELAY: Duration = Duration::from_secs(1);
/// How often to look whether an installation has ended.
const INSTALL_POLL: Duration = Duration::from_millis(100);
/// `SHOW_MESSAGE_NOTIFICATION_GROUP`.
pub(crate) const MESSAGES: &str = "LSP window/showMessage";
/// The notifications about servers that aren't there, which have no counterpart in IntelliJ's LSP
/// support: there, each language's plugin asks in its own way.
const INSTALLATION: &str = "Language server installation";
/// The notification group `language.service.stopped.or.restarted`.
const STOPPED: &str = "Language service stopped or restarted";
/// The project property with the files' levels.
const HIGHLIGHT_LEVELS_KEY: &str = "highlighting.levels";

/// A plugin's server.
#[derive(Clone, Copy)]
struct Server {
    plugin: &'static Plugin,
    server: &'static jolt_plugins::Server,
}

/// The names of the plugin and its server.
pub(crate) type ServerKey = (&'static str, &'static str);

impl Server {
    fn key(self) -> ServerKey {
        (self.plugin.name(), &self.server.id)
    }

    /// What the user has to install for it.
    fn installed_as(self) -> &'static str {
        self.server.installed_as.as_ref().unwrap_or(&self.server.name)
    }

    fn supports(self, path: &Path) -> bool {
        let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else { return false };
        self.server.file_patterns.iter().any(|pattern| matches_pattern(pattern, &name))
    }
}

/// A server as the status bar shows it (`LspClientWidgetItem`).
#[derive(Clone, Debug)]
pub(crate) struct Service {
    pub run: usize,
    /// With its version.
    pub name: String,
    pub state: State,
    /// Whether it is for the current file.
    pub for_file: bool,
    pub has_error_output: bool,
}

/// A message of LangBundle.
pub(crate) fn lang_message(key: &str, args: &[&str], cx: &App) -> gpui::SharedString {
    jolt_ui::popup_menu::ActionTexts::message("messages.LangBundle", key, args, cx).unwrap_or_default()
}

/// What a plugin gives its server.
#[derive(Default)]
struct Options {
    initialization: Option<serde_json::Value>,
    configuration: Option<serde_json::Value>,
}

struct Running {
    /// Which run its events are from.
    run: usize,
    server: Server,
    client: Client,
    open: HashSet<PathBuf>,
    progress: HashMap<String, ProcessId>,
    questions: pulling::Questions,
}

/// What the servers found in some file has changed.
pub(crate) struct ProblemsChanged;

impl gpui::EventEmitter<ProblemsChanged> for LanguageServers {}

pub(crate) struct LanguageServers {
    root: PathBuf,
    window: AnyWindowHandle,
    editors: Entity<EditorArea>,
    processes: Entity<BackgroundProcesses>,
    /// Empty until the plugins are loaded.
    servers: Vec<Server>,
    running: Vec<Running>,
    /// Those that stopped unexpectedly, until they start again.
    terminated: Vec<(usize, Server, Client)>,
    /// Stopped by the user while these files were open: one starts again when another opens.
    halted: HashMap<ServerKey, HashSet<PathBuf>>,
    /// Being looked for, or about to be restarted.
    pending: HashSet<ServerKey>,
    /// Not there, or crashed too often: these don't start by themselves.
    blocked: HashSet<ServerKey>,
    /// What the user has been asked to install: one package can have several servers.
    offered: HashSet<&'static str>,
    crashes: HashMap<ServerKey, Vec<Instant>>,
    last_run: usize,
    /// The files that are open in servers for a while ([`Self::lend`]), each with the runs that opened it for that.
    lent: HashMap<PathBuf, lending::Lent>,
    /// The editors that have shown the servers' diagnostics.
    shown: HashSet<gpui::EntityId>,
    /// The files' levels that aren't the default, by their paths from the project's folder.
    levels: serde_json::Map<String, serde_json::Value>,
    events: async_channel::Sender<(usize, Event)>,
}

/// Asks all the servers of a file something that they answer with a list, if there are any to ask. The answer has none if none of them
/// can say now.
pub(crate) fn answers_of<T, F>(
    servers: &gpui::WeakEntity<LanguageServers>,
    path: &Path,
    ask: impl Fn(&Client, &Path) -> Option<F>,
    cx: &App,
) -> Option<Task<Option<Vec<(Client, T)>>>>
where
    T: Send + 'static,
    F: Future<Output = Option<Vec<T>>> + Send + 'static,
{
    let servers = servers.upgrade()?;
    let asked = servers.read(cx).runs_of(path).filter_map(|(_, client)| {
        let (answer, client) = (ask(client, path)?, client.clone());
        Some(async move { Some(answer.await?.into_iter().map(|found| (client.clone(), found)).collect::<Vec<_>>()) })
    });
    let asked: Vec<_> = asked.collect();
    if asked.is_empty() {
        return None;
    }
    Some(cx.background_spawn(async move {
        let answers = futures::future::join_all(asked).await;
        answers.iter().any(Option::is_some).then(|| answers.into_iter().flatten().flatten().collect())
    }))
}

impl LanguageServers {
    pub fn new(
        root: PathBuf,
        window: AnyWindowHandle,
        editors: Entity<EditorArea>,
        processes: Entity<BackgroundProcesses>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (events, received) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok((run, event)) = received.recv().await {
                if this.update(cx, |this, cx| this.received(run, event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let plugins = cx.background_spawn(async { jolt_plugins::bundled() }).await;
            this.update(cx, |this, cx| {
                let servers = plugins.iter().flat_map(|plugin| plugin.servers().iter().map(move |server| Server { plugin, server }));
                this.servers = servers.collect();
                this.sync(cx);
            })
            .ok();
        })
        .detach();
        cx.observe(&editors, |this, _, cx| this.sync(cx)).detach();
        cx.on_release(|this, _| this.running.iter().for_each(|running| running.client.stop())).detach();
        let levels = jolt_settings::ProjectProperties::get_own(&root, HIGHLIGHT_LEVELS_KEY);
        Self {
            root,
            window,
            editors,
            processes,
            servers: Vec::new(),
            running: Vec::new(),
            terminated: Vec::new(),
            halted: HashMap::new(),
            pending: HashSet::new(),
            blocked: HashSet::new(),
            offered: HashSet::new(),
            crashes: HashMap::new(),
            last_run: 0,
            lent: HashMap::new(),
            shown: HashSet::new(),
            levels: levels.and_then(|levels| levels.as_object().cloned()).unwrap_or_default(),
            events,
        }
    }

    /// Makes the servers and the files open in them fit the open editors (`filesOpened`,
    /// `closeUnneededFiles`): starts the servers they need, and closes the files that no editor
    /// shows, once they are saved.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_empty() || !jolt_settings::trusted_projects::is_trusted(&self.root) {
            return;
        }
        let editors = self.editors.clone();
        let editors = editors.read(cx);
        let wanted: Vec<PathBuf> = editors.open_text_files(cx).into_iter().filter(|path| self.is_supported(path, editors, cx)).collect();
        let unsaved = editors.unsaved_paths();
        let mut closed_files = Vec::new();
        for running in &mut self.running {
            let is_wanted = |path: &PathBuf| wanted.contains(path) || unsaved.contains(path) || self.lent.contains_key(path);
            let closed: Vec<PathBuf> = running.open.iter().filter(|path| !is_wanted(path)).cloned().collect();
            for path in closed {
                running.client.close(&path);
                running.open.remove(&path);
                closed_files.push(path);
            }
        }
        // An editor that is new shows what the servers have found so far.
        let shown: Vec<_> = wanted.iter().flat_map(|path| editors.editors_of(path).into_iter().map(move |editor| (path, editor))).collect();
        let fresh: HashSet<PathBuf> =
            shown.iter().filter(|(_, editor)| !self.shown.contains(&editor.entity_id())).map(|(path, _)| (*path).clone()).collect();
        let new_editors = shown.iter().filter(|(_, editor)| !self.shown.contains(&editor.entity_id()));
        let new_editors: Vec<_> = new_editors.map(|(path, editor)| ((*path).clone(), editor.clone())).collect();
        self.shown = shown.iter().map(|(_, editor)| editor.entity_id()).collect();
        let mut missing = Vec::new();
        let mut opened = Vec::new();
        let mut new_files = Vec::new();
        self.halted.retain(|_, files| {
            files.retain(|file| wanted.contains(file));
            !files.is_empty()
        });
        for server in &self.servers {
            let mut files = wanted.iter().filter(|path| server.supports(path)).peekable();
            if files.peek().is_none() {
                continue;
            }
            let Some(running) = self.running.iter_mut().find(|running| running.server.key() == server.key()) else {
                let halted = self.halted.get(&server.key());
                if files.any(|file| halted.is_none_or(|halted| !halted.contains(file))) {
                    missing.push(*server);
                }
                continue;
            };
            if running.client.state() != State::Running {
                continue;
            }
            let mut new = Vec::new();
            for path in files.filter(|path| !running.open.contains(*path)).cloned().collect::<Vec<_>>() {
                if let Some(editor) = editors.cached_editor(&path) {
                    running.client.open(&path, language_id(&path).as_str(), editor.read(cx).document().rope());
                    // Such as one restored after a crash.
                    if unsaved.contains(&path)
                        && let Some(saved) = std::fs::read(&path).ok().and_then(|bytes| jolt_editor::document::decode(&bytes, &path))
                    {
                        running.client.set_saved_text(&path, saved.rope().clone());
                    }
                    opened.push(editor.clone());
                    new.push(path.clone());
                    running.open.insert(path);
                }
            }
            new_files.push((running.run, new));
        }
        for (path, editor) in new_editors {
            let (this, file, hovered) = (cx.weak_entity(), path.clone(), path.clone());
            let documentation: DocumentationProvider =
                Rc::new(move |offset, cx| this.update(cx, |this, cx| this.documentation(&hovered, offset, cx)).ok().flatten());
            let this = cx.weak_entity();
            let actions: ActionProvider =
                Rc::new(move |request, cx| this.update(cx, |this, cx| this.actions(&path, request, cx)).ok().flatten());
            let navigation = Rc::new(crate::navigation::Navigator {
                servers: cx.weak_entity(),
                editors: self.editors.downgrade(),
                path: file.clone(),
                root: self.root.clone(),
            });
            let refactoring = Rc::new(crate::refactoring::Refactorer { servers: cx.weak_entity(), path: file.clone() });
            let commands = Rc::new(crate::command_actions::Commands { servers: cx.weak_entity(), path: file.clone() });
            let names = Rc::new(crate::semantic_colors::Names { servers: cx.weak_entity(), path: file.clone() });
            let hints = Rc::new(crate::inlay_hints::Hints {
                servers: cx.weak_entity(),
                editors: self.editors.downgrade(),
                path: file.clone(),
                found: Default::default(),
            });
            let lenses = Rc::new(crate::code_lens::Lenses {
                servers: cx.weak_entity(),
                editors: self.editors.downgrade(),
                path: file.clone(),
                found: Default::default(),
            });
            let links = Rc::new(crate::document_links::Links {
                servers: cx.weak_entity(),
                editors: self.editors.downgrade(),
                path: file.clone(),
                found: Default::default(),
            });
            let colors = crate::document_links::colors(cx.weak_entity(), file.clone());
            let folding = Rc::new(crate::folding::Ranges { servers: cx.weak_entity(), path: file.clone() });
            let (this, leveled) = (cx.weak_entity(), file.clone());
            let level_handler: jolt_editor::LevelHandler =
                Rc::new(move |level, cx| drop(this.update(cx, |this, cx| this.set_highlight_level(&leveled, level, cx))));
            let level = self.highlight_level(&file);
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
            let completion = Rc::new(Suggestions { servers: cx.weak_entity(), path: file });
            editor.update(cx, |editor, cx| {
                editor.set_highlight_level(level, cx);
                editor.set_level_handler(Some((name, level_handler)));
                editor.set_completion_provider(Some(completion.clone()));
                editor.set_parameter_info_provider(Some(completion.clone()));
                editor.set_occurrence_provider(Some(completion));
                editor.set_documentation_provider(Some(documentation));
                editor.set_action_provider(Some(actions));
                editor.set_navigation_provider(Some(navigation));
                editor.set_refactoring_provider(Some(refactoring));
                editor.set_command_provider(Some(commands));
                editor.set_semantic_provider(Some(names));
                editor.set_inlay_hint_provider(Some(hints));
                editor.set_color_provider(Some(colors));
                editor.set_code_lens_provider(Some(lenses));
                editor.set_link_provider(Some(links));
                editor.set_folding_provider(Some(folding));
            });
        }
        for (run, new) in new_files {
            self.ask_about_opened(run, new, cx);
        }
        // The server is to be asked about what they show.
        for editor in opened {
            editor.update(cx, |editor, cx| {
                editor.refresh_names(cx);
                editor.refresh_inlay_hints(cx);
                editor.refresh_colors(cx);
                editor.refresh_code_lenses(cx);
                editor.refresh_links(cx);
                editor.refresh_folding(cx);
            });
        }
        for path in closed_files.iter().chain(&fresh) {
            self.show_diagnostics(path, cx);
        }
        for server in missing {
            self.locate(server, cx);
        }
    }

    /// The servers that run or crashed, for the status bar (`LspWidgetItemsProvider`): those for
    /// `file` come before the others.
    pub(crate) fn services(&self, file: Option<&Path>) -> Vec<Service> {
        let running = self.running.iter().map(|running| (running.run, running.server, &running.client));
        let terminated = self.terminated.iter().map(|(run, server, client)| (*run, *server, client));
        let mut services: Vec<_> = running.chain(terminated).collect();
        // As the plugins list them, whichever started first.
        services.sort_by_key(|(_, server, _)| self.servers.iter().position(|listed| listed.key() == server.key()));
        let services = services.into_iter().map(|(run, server, client)| Service {
            run,
            name: match client.server_version() {
                Some(version) => format!("{} {version}", server.server.name),
                None => server.server.name.clone(),
            },
            state: client.state(),
            for_file: file.is_some_and(|file| file.starts_with(&self.root) && server.supports(file)),
            has_error_output: !client.error_output().is_empty(),
        });
        let mut services: Vec<_> = services.collect();
        services.sort_by_key(|service| (!service.for_file, service.state != State::ShutdownUnexpectedly));
        services
    }

    /// Stops a server and starts it anew (`restartClient`).
    pub(crate) fn restart(&mut self, run: usize, cx: &mut Context<Self>) {
        let Some(server) = self.halt(run, cx) else { return };
        self.halted.remove(&server.key());
        self.crashes.remove(&server.key());
        self.blocked.remove(&server.key());
        self.locate(server, cx);
        let title = lang_message("language.services.0.server.restarted.notification.title", &[&server.server.name], cx);
        self.notify_user(Notification::new(STOPPED, title, "", NotificationType::Information), cx);
    }

    /// Stops a server until a file needs it (`stopRunningServer`).
    pub(crate) fn stop(&mut self, run: usize, cx: &mut Context<Self>) {
        let Some(server) = self.halt(run, cx) else { return };
        let title = lang_message("language.services.0.server.stopped.notification.title", &[&server.server.name], cx);
        let content = lang_message("language.services.server.stopped.notification.content", &[], cx);
        self.notify_user(Notification::new(STOPPED, title, content, NotificationType::Information), cx);
    }

    fn halt(&mut self, run: usize, cx: &mut Context<Self>) -> Option<Server> {
        if let Some(index) = self.terminated.iter().position(|(terminated, ..)| *terminated == run) {
            return Some(self.terminated.remove(index).1);
        }
        let index = self.running.iter().position(|running| running.run == run)?;
        let running = self.running.remove(index);
        running.client.stop();
        let (server, client) = (running.server, running.client.clone());
        self.forget(running, cx);
        log::info!("{client}: stopped by the user");
        let open = self.editors.read(cx).open_text_files(cx).into_iter().filter(|path| server.supports(path));
        self.halted.insert(server.key(), open.collect());
        Some(server)
    }

    /// Clears what a server that is gone showed.
    fn forget(&mut self, running: Running, cx: &mut Context<Self>) {
        for path in &running.open {
            self.show_diagnostics(path, cx);
        }
        for id in running.progress.into_values() {
            self.processes.update(cx, |processes, cx| processes.finish(id, cx));
        }
        cx.emit(ProblemsChanged);
        cx.notify();
    }

    /// What a server wrote to its error stream, by its name (`openLspServerErrorOutput`).
    pub(crate) fn error_output(&self, run: usize) -> Option<(String, String)> {
        let terminated = self.terminated.iter().map(|(run, server, client)| (*run, server, client));
        let mut all = self.running.iter().map(|running| (running.run, &running.server, &running.client)).chain(terminated);
        let (_, server, client) = all.find(|(found, ..)| *found == run)?;
        Some((server.server.name.clone(), client.error_output()))
    }

    /// Those that run, whatever files are open.
    pub(crate) fn clients(&self) -> impl Iterator<Item = &Client> {
        self.running.iter().map(|running| &running.client)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn editors(&self) -> &Entity<EditorArea> {
        &self.editors
    }

    /// Whether a server for files of a type can do something, or may be able to: one that isn't running can't be asked.
    pub(crate) fn may_serve(&self, file_type: &crate::file_type::FileType, can: impl Fn(&Client) -> bool) -> bool {
        self.servers.iter().filter(|server| file_type.sample_names().any(|name| server.supports(Path::new(&name)))).any(|server| {
            let running = self.running.iter().find(|running| running.server.key() == server.key());
            running.is_none_or(|running| running.client.state() != State::Running || can(&running.client))
        })
    }

    /// The servers a file is open in.
    pub(crate) fn clients_of(&self, path: &Path) -> impl Iterator<Item = &Client> {
        self.running.iter().filter(move |running| running.open.contains(path)).map(|running| &running.client)
    }

    /// Waits for an answer as a process that the user can see and cancel; none if cancelled.
    pub(crate) fn wait_for<T: 'static>(
        &self,
        title: &str,
        answer: impl Future<Output = T> + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Option<T>> {
        let (cancel, cancelled) = futures::channel::oneshot::channel::<()>();
        let cancel = std::cell::Cell::new(Some(cancel));
        let cancel: Rc<dyn Fn(&mut App)> = Rc::new(move |_| drop(cancel.take()));
        let processes = self.processes.clone();
        let status = Status { text: "".into(), details: "".into(), fraction: None };
        let id = processes.update(cx, |processes, cx| processes.start(title.to_owned(), Some(cancel), status, cx));
        cx.spawn(async move |_, cx| {
            let answer = match futures::future::select(Box::pin(answer), cancelled).await {
                futures::future::Either::Left((answer, _)) => Some(answer),
                futures::future::Either::Right(_) => None,
            };
            processes.update(cx, |processes, cx| processes.finish(id, cx));
            answer
        })
    }

    /// What else the servers would change if files or folders were renamed or moved, each from the first path to the second
    /// (`sendWillRenameFilesRequests`); none if they don't want to know of it.
    pub(crate) fn will_rename(
        &self,
        files: &[(PathBuf, PathBuf)],
        cx: &App,
    ) -> Option<impl Future<Output = Vec<FileChange>> + Send + use<>> {
        /// `WILL_RENAME_FILES_TIMEOUT`.
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(1);
        let asked = self.running.iter().filter_map(|running| Some((running.client.clone(), running.client.will_rename(files)?)));
        let asked: Vec<_> = asked.map(|(client, answer)| (client, answer, cx.background_executor().timer(PATIENCE))).collect();
        (!asked.is_empty()).then(|| async move {
            let one = |(client, answer, patience): (Client, _, _)| async move {
                let answer = futures::future::select(Box::pin(answer), Box::pin(patience)).await;
                let changes: Vec<FileChange> = match answer {
                    futures::future::Either::Left((Ok(changes), _)) => changes,
                    futures::future::Either::Left((Err(error), _)) => {
                        log::warn!("{client}: cannot tell what refers to a renamed file: {error}");
                        return Vec::new();
                    }
                    futures::future::Either::Right(_) => {
                        log::warn!("{client}: takes too long to tell what refers to a renamed file");
                        return Vec::new();
                    }
                };
                let is_old = |change: &FileChange| match change {
                    FileChange::Edit { path, version: Some(version), .. } => {
                        client.version(path).is_some_and(|current| current != *version)
                    }
                    _ => false,
                };
                if changes.iter().any(is_old) { Vec::new() } else { changes }
            };
            futures::future::join_all(asked.into_iter().map(one)).await.into_iter().flatten().collect()
        })
    }

    /// The servers a file is open in, each with its run.
    pub(crate) fn runs_of(&self, path: &Path) -> impl Iterator<Item = (usize, &Client)> {
        self.running.iter().filter(move |running| running.open.contains(path)).map(|running| (running.run, &running.client))
    }

    fn level_key(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).to_string_lossy().into_owned()
    }

    /// Which problems a file shows (`HighlightingSettingsPerFile`).
    fn highlight_level(&self, path: &Path) -> HighlightLevel {
        self.levels.get(&self.level_key(path)).and_then(|level| HighlightLevel::of_id(level.as_str()?)).unwrap_or_default()
    }

    fn set_highlight_level(&mut self, path: &Path, level: HighlightLevel, cx: &mut Context<Self>) {
        let key = self.level_key(path);
        if level == HighlightLevel::default() {
            self.levels.remove(&key);
        } else {
            self.levels.insert(key, level.id().into());
        }
        jolt_settings::ProjectProperties::set_own(&self.root, HIGHLIGHT_LEVELS_KEY, self.levels.clone().into());
        for editor in self.editors.read(cx).editors_of(path) {
            editor.update(cx, |editor, cx| editor.set_highlight_level(level, cx));
        }
        self.show_diagnostics(path, cx);
    }

    /// Shows what all the servers found in a file in its editors (`collectHighlightInfos`).
    fn show_diagnostics(&self, path: &Path, cx: &mut Context<Self>) {
        let found = self.running.iter().filter(|running| running.open.contains(path)).flat_map(|running| running.client.diagnostics(path));
        let level = self.highlight_level(path);
        let diagnostics: Vec<_> =
            found.map(crate::diagnostics::editor_diagnostic).filter(|diagnostic| level.shows(diagnostic.severity)).collect();
        for editor in self.editors.read(cx).editors_of(path) {
            editor.update(cx, |editor, cx| {
                editor.set_diagnostics(diagnostics.clone(), cx);
                editor.refresh_occurrences(cx);
            });
        }
    }

    /// Asks the servers a file is open in for the documentation of what is at `offset`
    /// (`LspDocumentationTargetProvider`): the first with any has it.
    fn documentation(&self, path: &Path, offset: usize, cx: &mut Context<Self>) -> Option<Task<Option<HoverDocumentation>>> {
        let running = self.running.iter().filter(|running| running.open.contains(path));
        let asked: Vec<_> = running.filter_map(|running| running.client.hover(path, offset)).collect();
        (!asked.is_empty()).then(|| {
            cx.background_spawn(async move {
                for hover in asked {
                    if let Some(hover) = hover.await {
                        return Some(HoverDocumentation { range: hover.range, documentation: shown_documentation(hover.documentation) });
                    }
                }
                None
            })
        })
    }

    /// Asks the servers for files like `path` for the documentation of what is at a place in it, open or not.
    pub(crate) fn documentation_at(
        &self,
        path: &Path,
        position: jolt_lsp::types::Position,
        cx: &App,
    ) -> Task<Option<jolt_ui::documentation_pane::Documentation>> {
        let running = self.running.iter().filter(|running| running.server.supports(path));
        let asked: Vec<_> = running.filter_map(|running| running.client.documentation_at(path, position)).collect();
        cx.background_spawn(async move {
            for found in asked {
                if let Some(found) = found.await {
                    return Some(shown_documentation(found));
                }
            }
            None
        })
    }

    /// Asks the servers a file is open in for what they can do there (`getActionsToShow`).
    fn actions(&self, path: &Path, request: ActionRequest, cx: &mut Context<Self>) -> Option<Task<Vec<ContextAction>>> {
        let mut fixes = Vec::new();
        let mut others = Vec::new();
        let clients: HashMap<usize, Client> = self.running.iter().map(|running| (running.run, running.client.clone())).collect();
        for running in self.running.iter().filter(|running| running.open.contains(path)) {
            let (client, run) = (&running.client, running.run);
            let severity = |diagnostic: &_| crate::diagnostics::editor_diagnostic(Clone::clone(diagnostic)).severity;
            let ask = |diagnostic: &_| Some((run, severity(diagnostic), client.quick_fixes(path, diagnostic)?));
            let diagnostics = client.diagnostics(path);
            let offset = match &request {
                ActionRequest::Problem(range, message) => {
                    let this = |found: &&jolt_lsp::Highlighting<jolt_lsp::types::Diagnostic>| {
                        found.range == *range && found.info.message == message.as_ref()
                    };
                    fixes.extend(diagnostics.iter().filter(this).filter_map(|diagnostic| ask(diagnostic)));
                    continue;
                }
                ActionRequest::Fixes(offset) | ActionRequest::All(offset, _) => *offset,
            };
            let (at, elsewhere): (Vec<_>, Vec<_>) =
                diagnostics.iter().partition(|diagnostic| (diagnostic.range.start..=diagnostic.range.end).contains(&offset));
            fixes.extend(at.iter().filter_map(|diagnostic| ask(diagnostic)));
            let ActionRequest::All(_, range) = &request else { continue };
            // Without an error there, those of the line's other errors.
            if !at.iter().any(|diagnostic| severity(diagnostic) == Severity::Error)
                && let Some(text) = client.text(path)
            {
                let line = |offset: usize| text.char_to_line(offset.min(text.len_chars()));
                let near = elsewhere.iter().filter(|found| line(found.range.start) == line(offset) && severity(found) == Severity::Error);
                fixes.extend(near.filter_map(|diagnostic| ask(diagnostic)));
            }
            others.extend(client.intentions(path, range.clone()).map(|asked| (run, asked)));
        }
        if fixes.is_empty() && others.is_empty() {
            return None;
        }
        let version = self.version(path);
        let path = path.to_owned();
        Some(cx.spawn(async move |this, _| {
            let mut found: Vec<ContextAction> = Vec::new();
            let mut add = |run: usize, fixes: Option<Severity>, actions: Vec<Action>| {
                for action in actions {
                    // Several diagnostics of one problem have the same fixes.
                    if found.iter().any(|known| known.text == action.title) {
                        continue;
                    }
                    let (this, path, text) = (this.clone(), path.clone(), action.title.clone());
                    let changed = clients.get(&run).cloned().map(|client| {
                        let (action, path) = (action.clone(), path.clone());
                        Rc::new(move |cx: &mut App| {
                            let changed = (client.version(&path) == version)
                                .then(|| client.changed_text(action.clone(), &path, jolt_editor::plain_text));
                            cx.background_spawn(async move { changed?.await })
                        }) as jolt_editor::ChangedText
                    });
                    let run = move |window: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| this.run_action(run, action.clone(), &path, version, window, cx)).ok();
                    };
                    found.push(ContextAction { fixes, changed, ..ContextAction::new(text, run) });
                }
            };
            for (run, severity, asked) in fixes {
                add(run, Some(severity), asked.await);
            }
            for (run, asked) in others {
                add(run, None, asked.await);
            }
            found.sort_by_key(|action| std::cmp::Reverse(action.fixes));
            found
        }))
    }

    /// The errors in the project's files, whether they are open or not, by file (`ProblemsCollector`):
    /// at the servers' positions.
    pub(crate) fn project_errors(&self) -> std::collections::BTreeMap<PathBuf, Vec<jolt_lsp::types::Diagnostic>> {
        let mut errors: std::collections::BTreeMap<PathBuf, Vec<_>> = Default::default();
        for (path, found) in self.running.iter().flat_map(|running| running.client.published()) {
            let of_file = found.into_iter().filter(|info| info.severity == Some(jolt_lsp::types::DiagnosticSeverity::ERROR));
            let of_file: Vec<_> = of_file.collect();
            if !of_file.is_empty() && path.starts_with(&self.root) {
                errors.entry(path).or_default().extend(of_file);
            }
        }
        errors
    }

    /// Whether a server that has the file open is at work, so that more problems may come.
    pub(crate) fn is_analyzing(&self, path: &Path) -> bool {
        self.running.iter().any(|running| running.open.contains(path) && !running.progress.is_empty())
    }

    /// The version of a file's text, which its edits must be for.
    fn version(&self, path: &Path) -> Option<i32> {
        self.running.iter().find_map(|running| running.client.version(path))
    }

    /// Makes the changes of an action offered for `version` of the text of `path`, then runs its
    /// command (`LspIntentionAction.invoke`).
    pub(crate) fn run_action(
        &mut self,
        run: usize,
        action: Action,
        path: &Path,
        version: Option<i32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(running) = self.running.iter().find(|running| running.run == run) else { return };
        let (client, title, path) = (running.client.clone(), action.title.clone(), path.to_owned());
        let (solves, extracts) = (action.solves.clone(), action.is_extraction());
        let resolved = client.resolve_action(action);
        let (fixing, name) = (client.clone(), title.clone());
        cx.spawn_in(window, async move |this, cx| {
            let resolved = resolved.await;
            let (done, made) = futures::channel::oneshot::channel();
            let started = this.update_in(cx, |this, window, cx| {
                let (changes, command) = resolved?;
                if this.version(&path) != version {
                    return Err("the text has changed meanwhile".to_owned());
                }
                let before = fixing.text(&path);
                let changes_text = !changes.is_empty();
                // What was taken out is ready to be named where the server puts the caret.
                let has_place = |change: &FileChange| matches!(change, FileChange::Edit { path: changed, edits, .. } if *changed == path && edits.iter().any(|edit| edit.is_snippet));
                let names = extracts && changes.iter().any(has_place);
                this.make_changes(run, &name, true, changes, move |_, result, _, _| drop(done.send(result)), window, cx);
                Ok((command, before.filter(|_| changes_text), names))
            });
            let (command, before, names) = match started {
                Ok(Ok(started)) => started,
                Ok(Err(error)) => return this.update(cx, |this, cx| this.cannot_do(&client, &title, &path, error, cx)).unwrap_or_default(),
                Err(_) => return,
            };
            // The window may close while it asks.
            let Ok(made) = made.await else { return };
            let result = match made {
                Ok(()) => {
                    let named = this.update(cx, |this, cx| this.editors.read(cx).cached_editor(&path).filter(|_| names));
                    if let Ok(Some(editor)) = named {
                        // The servers get the text only after this.
                        cx.update(|window, cx| {
                            let rename = async move |cx: &mut gpui::AsyncWindowContext| {
                                editor.update_in(cx, |editor, window, cx| editor.rename_at_caret(window, cx)).ok();
                            };
                            window.spawn(cx, rename).detach();
                        })
                        .ok();
                    }
                    if let (Some(problem), Some(before)) = (solves, before) {
                        fixing.problem_solved(&path, problem, before);
                    }
                    match command {
                        Some(command) => client.execute_command(command).await.map_err(|error| error.to_string()),
                        None => Ok(()),
                    }
                }
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                this.update(cx, |this, cx| this.cannot_do(&client, &title, &path, error, cx)).ok();
            }
        })
        .detach();
    }

    fn cannot_do(&self, client: &Client, title: &str, path: &Path, error: String, cx: &mut Context<Self>) {
        log::warn!("{client}: cannot do \"{title}\": {error}");
        if let Some(editor) = self.editors.read(cx).cached_editor(path) {
            editor.update(cx, |editor, cx| editor.information_hint(format!("Cannot do this: {error}"), cx));
        }
    }

    /// Changes files as a server says, all of them or none (`applyWorkspaceEdit`), once they can be written; `done` gets how
    /// it went.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn make_changes(
        &mut self,
        run: usize,
        name: &str,
        asks: bool,
        changes: Vec<FileChange>,
        done: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, files) = (name.to_owned(), read_only_status::edited_files(&changes));
        let make = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| match answer {
            Ok(()) => this.make_writable_changes(run, &name, asks, changes, done, window, cx),
            Err(error) => done(this, Err(error), window, cx),
        };
        ReadonlyStatusHandler::of(&self.editors, cx).ensure_writable(files, self, make, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn make_writable_changes(
        &mut self,
        run: usize,
        name: &str,
        asks: bool,
        changes: Vec<FileChange>,
        done: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.running.iter().find(|running| running.run == run).map(|running| &running.client);
        for change in &changes {
            if let FileChange::Edit { path, version: Some(version), .. } = change
                && client.and_then(|client| client.version(path)).is_some_and(|current| current != *version)
            {
                return done(self, Err("the text has changed meanwhile".into()), window, cx);
            }
        }
        let made = crate::editor_area::back_in(window, cx, done);
        self.editors.update(cx, |editors, cx| editors.make_changes(name, asks, changes, window, cx, made));
    }

    /// `isSupportedFile`, for any server: a file of the project that isn't excluded, nor too large.
    fn is_supported(&self, path: &Path, editors: &EditorArea, cx: &App) -> bool {
        path.starts_with(&self.root)
            && self.servers.iter().any(|server| server.supports(path))
            && !editors.is_excluded(path)
            && editors.cached_editor(path).is_some_and(|editor| editor.read(cx).document().language_features)
    }

    fn locate(&mut self, server: Server, cx: &mut Context<Self>) {
        let key = server.key();
        if self.blocked.contains(&key) || !self.pending.insert(key) {
            return;
        }
        if self.running.len() + self.pending.len() > MAX_SERVERS {
            log::warn!("Not starting {}: {MAX_SERVERS} language servers run already", server.server.name);
            self.pending.remove(&key);
            self.blocked.insert(key);
            return;
        }
        let root = self.root.clone();
        let found = cx.background_spawn(async move {
            let folder = root.clone();
            let find_files = std::sync::Arc::new(move |name: &str| {
                let mut files = jolt_worker::parallel::walk_files(&folder, Some(&crate::project_view::exclusions(&folder)));
                files.retain(|file| file.file_name().is_some_and(|file| file == name));
                files
            });
            let project = Project { root, find_files };
            let id = &server.server.id;
            let source = server.plugin.locate(id, &project)?;
            let mut options = Options::default();
            if matches!(source, ServerSource::Installed(_)) {
                // A server without its options still does most of its work.
                let parsed = |what: &str, text: anyhow::Result<Option<String>>| -> Option<serde_json::Value> {
                    let value = text.and_then(|text| Ok(text.map(|text| serde_json::from_str(&text)).transpose()?));
                    value.inspect_err(|error| log::error!("{}: no {what}: {error:#}", server.server.name)).ok()?
                };
                options.initialization = parsed("initialization options", server.plugin.initialization_options(id, &project));
                options.configuration = parsed("configuration", server.plugin.configuration(id, &project));
            }
            anyhow::Ok((source, options))
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                this.pending.remove(&key);
                match found {
                    Ok((ServerSource::Installed(command), options)) => this.start(server, command, options, cx),
                    Ok((source, _)) => {
                        this.blocked.insert(key);
                        this.offer(server, source, cx);
                    }
                    Err(error) => {
                        this.blocked.insert(key);
                        log::error!("{}: {error:#}", server.server.name);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn start(&mut self, server: Server, command: Command, options: Options, cx: &mut Context<Self>) {
        let config = ServerConfig {
            name: server.server.name.clone(),
            command: ServerCommand { program: command.program.into(), args: command.args, env: command.env, folder: self.root.clone() },
            roots: vec![self.root.clone()],
            initialization_options: options.initialization,
            configuration: options.configuration,
            documentation_layout: match server.server.documentation_layout {
                jolt_plugins::DocumentationLayout::SignatureFirst => DocumentationLayout::SignatureFirst,
                jolt_plugins::DocumentationLayout::PathAndSignature => DocumentationLayout::PathAndSignature,
                jolt_plugins::DocumentationLayout::SignatureLast => DocumentationLayout::SignatureLast,
            },
            saved_text_sources: server.server.saved_text_sources.clone(),
            check_progress: server.server.check_progress.clone(),
            formats_on_typing: server.server.formats_on_typing,
            switches_source_and_header: server.server.switches_source_and_header,
            action_kinds: server.server.action_kinds.clone(),
        };
        self.terminated.retain(|(_, terminated, _)| terminated.key() != server.key());
        self.last_run += 1;
        let (run, events) = (self.last_run, self.events.clone());
        let client = Client::start(config, Box::new(move |event| drop(events.try_send((run, event)))));
        self.running.push(Running { run, server, client, open: HashSet::new(), progress: HashMap::new(), questions: Default::default() });
        cx.notify();
    }

    fn received(&mut self, run: usize, event: Event, cx: &mut Context<Self>) {
        let Some(index) = self.running.iter().position(|running| running.run == run) else { return };
        match event {
            Event::StateChanged(State::Running) => {
                self.sync(cx);
                cx.notify();
            }
            Event::StateChanged(state) if state.is_stopped() => {
                let running = self.running.remove(index);
                let (server, client) = (running.server, running.client.clone());
                self.forget(running, cx);
                if state == State::ShutdownUnexpectedly {
                    self.terminated.push((run, server, client));
                    self.crashed(server, cx);
                }
            }
            Event::StateChanged(_) => {}
            Event::Diagnostics(path) => {
                self.show_diagnostics(&path, cx);
                cx.emit(ProblemsChanged);
            }
            Event::DiagnosticsOutdated => self.ask_again(index, cx),
            Event::ApplyEdit(request, edit) => {
                let (this, window) = (cx.weak_entity(), self.window);
                cx.defer(move |cx| {
                    let answered = window.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            let server =
                                this.running.iter().find(|running| running.run == run).map_or("", |running| &running.server.server.name);
                            // `LspServerNotificationsHandlerImpl.applyEdit`, a `WriteCommandAction`, which is undone without asking.
                            let named = || {
                                jolt_ui::popup_menu::ActionTexts::message("messages.LspBundle", "code.change.from.server", &[server], cx)
                            };
                            let name = edit.label.map(gpui::SharedString::from).or_else(named).unwrap_or_default();
                            let answer = move |this: &mut Self, result, _: &mut Window, _: &mut Context<Self>| {
                                if let Some(running) = this.running.iter().find(|running| running.run == run) {
                                    running.client.edit_applied(request, result);
                                }
                            };
                            this.make_changes(run, &name, false, edit.changes, answer, window, cx);
                        })
                    });
                    drop(answered);
                });
            }
            Event::ShowDocument(request, shown) => {
                let (this, window) = (cx.weak_entity(), self.window);
                cx.defer(move |cx| {
                    let answered = window.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            let success = match shown {
                                ShownDocument::Page(url) => {
                                    cx.open_url(&url);
                                    true
                                }
                                ShownDocument::File { path, takes_focus, selection } => {
                                    path.is_file()
                                        && this
                                            .editors
                                            .update(cx, |editors, cx| editors.show_document(path, selection, takes_focus, window, cx))
                                }
                            };
                            if let Some(running) = this.running.iter().find(|running| running.run == run) {
                                running.client.document_shown(request, success);
                            }
                        })
                    });
                    drop(answered);
                });
            }
            Event::NamesChanged => {
                for path in &self.running[index].open {
                    for editor in self.editors.read(cx).editors_of(path) {
                        editor.update(cx, |editor, cx| editor.refresh_names(cx));
                    }
                }
            }
            Event::HintsChanged => {
                for path in &self.running[index].open {
                    for editor in self.editors.read(cx).editors_of(path) {
                        editor.update(cx, |editor, cx| editor.refresh_inlay_hints(cx));
                    }
                }
            }
            Event::LensesChanged => {
                for path in &self.running[index].open {
                    for editor in self.editors.read(cx).editors_of(path) {
                        editor.update(cx, |editor, cx| editor.refresh_code_lenses(cx));
                    }
                }
            }
            Event::Progress(token, progress) => self.progressed(index, token, progress, cx),
            Event::Message(kind, message) => {
                // `createNotification`.
                let message = format!("{}: {}", self.running[index].server.server.name, without_escapes(&message));
                let kind = match kind {
                    MessageType::ERROR => NotificationType::Error,
                    MessageType::WARNING => NotificationType::Warning,
                    _ => NotificationType::Information,
                };
                self.notify_user(Notification::new(MESSAGES, "", escape_html(&message), kind), cx);
            }
        }
    }

    /// `onUnexpectedStop`: starts it again a little later, unless it crashes all the time.
    fn crashed(&mut self, server: Server, cx: &mut Context<Self>) {
        let key = server.key();
        if !may_restart(self.crashes.entry(key).or_default(), Instant::now()) {
            log::warn!("{} crashed more than {MAX_RESTARTS} times in {RESTART_WINDOW:?}: not restarting it", server.server.name);
            self.blocked.insert(key);
            return;
        }
        self.pending.insert(key);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTART_DELAY).await;
            this.update(cx, |this, cx| {
                this.pending.remove(&key);
                this.sync(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `notifyProgress`.
    fn progressed(&mut self, index: usize, token: String, progress: Option<Progress>, cx: &mut Context<Self>) {
        let running = &mut self.running[index];
        let Some(progress) = progress else {
            if let Some(id) = running.progress.remove(&token) {
                self.processes.update(cx, |processes, cx| processes.finish(id, cx));
            }
            return;
        };
        let status =
            Status { text: progress.title.into(), details: progress.details.unwrap_or_default().into(), fraction: progress.fraction };
        if let Some(id) = running.progress.get(&token) {
            // The user may have cancelled it, which ends it here at once.
            return self.processes.update(cx, |processes, cx| processes.set_status(*id, status, cx));
        }
        let title =
            jolt_ui::popup_menu::ActionTexts::message("messages.LspBundle", "progress.title.progress", &[&running.server.server.name], cx);
        let cancel = progress.cancellable.then(|| -> Rc<dyn Fn(&mut App)> {
            let (this, client, token, run) = (cx.weak_entity(), running.client.clone(), token.clone(), running.run);
            Rc::new(move |cx| {
                client.cancel_progress(&token);
                this.update(cx, |this, cx| {
                    let running = this.running.iter().find(|running| running.run == run);
                    if let Some(id) = running.and_then(|running| running.progress.get(&token)).copied() {
                        this.processes.update(cx, |processes, cx| processes.finish(id, cx));
                    }
                })
                .ok();
            })
        });
        let id = self.processes.update(cx, |processes, cx| processes.start(title.unwrap_or_default(), cancel, status, cx));
        running.progress.insert(token, id);
    }

    /// Asks whether to install a server that isn't there.
    fn offer(&mut self, server: Server, source: ServerSource, cx: &mut Context<Self>) {
        if !self.offered.insert(server.installed_as()) {
            return;
        }
        let title = format!("{} is not installed", server.installed_as());
        let purpose = format!("Jolt needs it for language features in {} files.", server.server.languages);
        let (content, action) = match source {
            ServerSource::Installed(_) | ServerSource::Npm(_) => return,
            ServerSource::Install(command) => {
                let this = cx.weak_entity();
                let line =
                    std::iter::once(program_name(&command.program)).chain(command.args.iter().cloned()).collect::<Vec<_>>().join(" ");
                let install = NotificationAction::expiring("Install", move |_, cx| {
                    let command = command.clone();
                    this.update(cx, |this, cx| this.install(server, command, cx)).ok();
                });
                (format!("{purpose} To install it, Jolt runs “{line}”."), Some(install))
            }
            ServerSource::Download(download) => {
                let url = download.url;
                let open = NotificationAction::expiring("Download", move |_, cx| cx.open_url(&url));
                (format!("{purpose} Download it and put it on your PATH."), Some(open))
            }
            ServerSource::Unavailable(reason) => (reason, None),
        };
        let mut notification = Notification::new(INSTALLATION, title, escape_html(&content), NotificationType::Information);
        notification.display_id = Some(format!("language.server.missing.{}", server.installed_as()).into());
        notification.suggestion = action.is_some();
        notification.sticky = true;
        notification.actions.extend(action);
        self.notify_user(notification, cx);
    }

    fn install(&mut self, server: Server, command: Command, cx: &mut Context<Self>) {
        let key = server.key();
        if !self.pending.insert(key) {
            return;
        }
        let name = server.installed_as().to_owned();
        let (stop, stopped) = async_channel::bounded::<()>(1);
        let cancel: Rc<dyn Fn(&mut App)> = Rc::new(move |_| {
            let _ = stop.try_send(());
        });
        let title = format!("Installing {name}");
        let process = self.processes.update(cx, |processes, cx| processes.start(title, Some(cancel), Status::default(), cx));
        let root = self.root.clone();
        let installed = cx.background_spawn(async move { run_installer(&command, &root, || stopped.try_recv().is_ok()) });
        cx.spawn(async move |this, cx| {
            let installed = installed.await;
            this.update(cx, |this, cx| {
                this.processes.update(cx, |processes, cx| processes.finish(process, cx));
                this.pending.remove(&key);
                match installed {
                    Ok(true) => {
                        for other in this.servers.iter().filter(|other| other.installed_as() == server.installed_as()) {
                            this.blocked.remove(&other.key());
                        }
                        this.offered.remove(server.installed_as());
                        this.sync(cx);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        let error = escape_html(&format!("{error:#}"));
                        let title = format!("Cannot install {name}");
                        this.notify_user(Notification::new(INSTALLATION, title, error, NotificationType::Error), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn notify_user(&self, notification: Notification, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.defer(move |cx| crate::workbench::notify(root.as_path(), notification, cx));
    }

    /// A file's text changed.
    pub fn document_changed(&mut self, path: &Path, change: &jolt_editor::DocumentChange, cx: &mut Context<Self>) {
        for running in self.running.iter().filter(|running| running.open.contains(path)) {
            running.client.change(path, change.range.clone(), &change.text);
        }
        self.problems_may_differ(path, cx);
    }

    /// A file's document was replaced.
    pub fn document_reloaded(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.read(cx).cached_editor(path) else { return };
        let text = editor.read(cx).text();
        let unsaved = self.editors.read(cx).unsaved_paths().iter().any(|unsaved| unsaved == path);
        for running in self.running.iter().filter(|running| running.open.contains(path)) {
            running.client.change(path, 0..usize::MAX, &text);
            // Unless it is a recovered one, it comes from the disk.
            if !unsaved {
                running.client.set_saved_text(path, editor.read(cx).document().rope().clone());
            }
        }
        self.problems_may_differ(path, cx);
    }

    /// The document has the text that is on the disk, and the servers know its changes.
    pub fn document_refreshed(&self, path: &Path, cx: &App) {
        let Some(editor) = self.editors.read(cx).cached_editor(path) else { return };
        for running in self.running.iter().filter(|running| running.open.contains(path)) {
            running.client.set_saved_text(path, editor.read(cx).document().rope().clone());
        }
    }

    /// Files changed on the disk.
    pub(crate) fn files_changed(&self, changes: Rc<crate::file_watcher::Changes>, cx: &mut Context<Self>) {
        let clients: Vec<Client> = self.clients().cloned().collect();
        let files = changes.files.clone();
        cx.background_spawn(async move { clients.iter().for_each(|client| client.files_changed(&files)) }).detach();
    }

    pub fn document_saved(&self, path: &Path) {
        for running in self.running.iter().filter(|running| running.open.contains(path)) {
            running.client.save(path);
        }
    }
}

/// The servers' suggestions in a file.
struct Suggestions {
    servers: gpui::WeakEntity<LanguageServers>,
    path: PathBuf,
}

impl CompletionProvider for Suggestions {
    fn suggest(&self, offset: usize, typed: bool, cx: &mut App) -> Option<Task<CompletionList>> {
        let servers = self.servers.upgrade()?;
        let running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
        let asked: Vec<_> =
            running.filter_map(|running| Some((running.client.clone(), running.client.suggestions(&self.path, offset, typed)?))).collect();
        let path = self.path.clone();
        (!asked.is_empty()).then(|| {
            cx.spawn(async move |_| {
                let mut list = CompletionList::default();
                for (client, asked) in asked {
                    let found = asked.await;
                    list.is_incomplete |= found.is_incomplete;
                    list.items.extend(found.items.into_iter().map(|suggestion| completion_item(&client, &path, suggestion)));
                }
                list
            })
        })
    }

    fn suggests_after(&self, character: char, cx: &App) -> bool {
        self.servers.upgrade().is_some_and(|servers| {
            let mut running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
            running.any(|running| running.client.suggests_after(character))
        })
    }
}

impl OccurrenceProvider for Suggestions {
    fn occurrences(&self, offset: usize, cx: &mut App) -> Option<Task<Vec<Occurrence>>> {
        let servers = self.servers.upgrade()?;
        let running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
        let asked: Vec<_> = running.filter_map(|running| running.client.occurrences(&self.path, offset)).collect();
        (!asked.is_empty()).then(|| {
            cx.spawn(async move |_| {
                let mut found = Vec::new();
                for asked in asked {
                    found.extend(asked.await);
                }
                found
            })
        })
    }
}

impl ParameterInfoProvider for Suggestions {
    fn parameters(&self, offset: usize, cx: &mut App) -> Option<Task<Option<ParameterInfo>>> {
        let servers = self.servers.upgrade()?;
        let running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
        let asked: Vec<_> = running.filter_map(|running| running.client.signatures(&self.path, offset)).collect();
        let is_full = CompletionSettings::get(cx).full_signatures;
        (!asked.is_empty()).then(|| {
            cx.spawn(async move |_| {
                // `findElementForParameterInfo`: the first server that knows.
                for asked in asked {
                    if let Some(found) = asked.await {
                        let shown = |signature: jolt_lsp::Signature| if is_full { signature } else { signature.parameters_only() };
                        let signatures = found.all.into_iter().map(shown);
                        let signatures =
                            signatures.map(|signature| Signature { label: signature.label.into(), current: signature.current });
                        return Some(ParameterInfo { signatures: signatures.collect(), highlighted: found.active });
                    }
                }
                None
            })
        })
    }

    fn is_available(&self, cx: &App) -> bool {
        self.servers.upgrade().is_some_and(|servers| {
            let mut running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
            running.any(|running| running.client.has_signature_help())
        })
    }

    fn asks_after(&self, character: char, cx: &App) -> bool {
        self.servers.upgrade().is_some_and(|servers| {
            let mut running = servers.read(cx).running.iter().filter(|running| running.open.contains(&self.path));
            running.any(|running| running.client.signature_help_after(character))
        })
    }
}

/// Parameter info that is always the same, for the debug port.
pub struct MadeUpParameters(pub ParameterInfo);

impl ParameterInfoProvider for MadeUpParameters {
    fn parameters(&self, _: usize, _: &mut App) -> Option<Task<Option<ParameterInfo>>> {
        Some(Task::ready(Some(self.0.clone())))
    }

    fn is_available(&self, _: &App) -> bool {
        true
    }

    fn asks_after(&self, character: char, _: &App) -> bool {
        matches!(character, '(' | ',')
    }
}

/// Usages that are always the same, for the debug port.
pub struct MadeUpUsages(pub Vec<Occurrence>);

impl OccurrenceProvider for MadeUpUsages {
    fn occurrences(&self, _: usize, _: &mut App) -> Option<Task<Vec<Occurrence>>> {
        Some(Task::ready(self.0.clone()))
    }
}

/// Suggestions given as LABEL|TAIL|TYPE|KIND, and |SNIPPET for one, for the debug port, that come after a while.
pub struct MadeUpSuggestions(pub Vec<String>, pub std::time::Duration);

impl CompletionProvider for MadeUpSuggestions {
    fn suggest(&self, _: usize, _: bool, cx: &mut App) -> Option<Task<CompletionList>> {
        let items = self.0.iter().map(|line| {
            let mut parts = line.splitn(5, '|').map(|part| gpui::SharedString::from(part.to_owned()));
            let mut next = || parts.next().unwrap_or_default();
            let (text, tail, type_text, kind) = (next(), next(), next(), next());
            let kind = serde_json::from_str::<CompletionItemKind>(&kind).ok();
            let snippet = Some(next()).filter(|snippet| !snippet.is_empty());
            CompletionItem {
                tail,
                type_text,
                icon: kind.and_then(completion_icon).map(Into::into),
                bold: kind == Some(CompletionItemKind::KEYWORD),
                strikeout: kind == Some(CompletionItemKind::VALUE),
                before: None,
                insert: snippet.clone().unwrap_or_else(|| text.clone()),
                is_snippet: snippet.is_some(),
                is_callable: kind.is_some_and(|kind| CALLABLE.contains(&kind)),
                ..CompletionItem::new(text)
            }
        });
        let found = CompletionList { items: items.collect(), is_incomplete: false };
        if self.1.is_zero() {
            return Some(Task::ready(found));
        }
        let timer = cx.background_executor().timer(self.1);
        Some(cx.spawn(async move |_| {
            timer.await;
            found
        }))
    }

    fn suggests_after(&self, _: char, _: &App) -> bool {
        false
    }
}

/// The kinds of what can be called.
const CALLABLE: [CompletionItemKind; 6] = [
    CompletionItemKind::METHOD,
    CompletionItemKind::FUNCTION,
    CompletionItemKind::CONSTRUCTOR,
    CompletionItemKind::CLASS,
    CompletionItemKind::STRUCT,
    CompletionItemKind::ENUM_MEMBER,
];

/// `LspCompletionSupport.createLookupElement`.
fn completion_item(client: &Client, path: &Path, suggestion: jolt_lsp::Suggestion) -> CompletionItem {
    let text = |text: Option<&str>| gpui::SharedString::from(text.unwrap_or_default().to_owned());
    let kind = suggestion.kind();
    let (client, path, label) = (client.clone(), path.to_owned(), text(Some(suggestion.label())));
    CompletionItem {
        tail: text(suggestion.tail()),
        type_text: text(suggestion.type_text()),
        icon: kind.and_then(completion_icon).map(Into::into),
        bold: kind == Some(CompletionItemKind::KEYWORD),
        strikeout: suggestion.is_deprecated(),
        match_text: text(Some(suggestion.match_text())),
        sort_text: suggestion.sort_text().map(|sort| sort.to_owned().into()),
        before: suggestion.before,
        after: suggestion.after,
        insert: suggestion.text.clone().into(),
        is_snippet: suggestion.is_snippet,
        is_file: matches!(kind, Some(CompletionItemKind::FILE | CompletionItemKind::FOLDER)),
        is_callable: kind.is_some_and(|kind| CALLABLE.contains(&kind)),
        details: Rc::new(move |cx| {
            let asked = client.suggestion_details(&path, &suggestion)?;
            let client = client.clone();
            Some(cx.spawn(async move |_| {
                let details = asked.await;
                let run = details.command.map(|command| {
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        let (ran, client) = (client.execute_command(command.clone()), client.clone());
                        cx.background_spawn(async move {
                            if let Err(error) = ran.await {
                                log::warn!("{client}: a suggestion's command failed: {error}");
                            }
                        })
                        .detach();
                    }) as Rc<dyn Fn(&mut Window, &mut App)>
                });
                CompletionDetails { documentation: Some(shown_documentation(details.documentation)), edits: details.edits, run }
            }))
        }),
        ..CompletionItem::new(label)
    }
}

/// `LspCompletionSupport.getIcon`.
fn completion_icon(kind: CompletionItemKind) -> Option<&'static str> {
    use jolt_ui::icons::{actions, file_types, nodes};
    Some(match kind {
        CompletionItemKind::TEXT => nodes::WORD,
        CompletionItemKind::METHOD => nodes::METHOD,
        CompletionItemKind::FUNCTION => nodes::FUNCTION,
        CompletionItemKind::CONSTRUCTOR | CompletionItemKind::CLASS => nodes::CLASS,
        CompletionItemKind::FIELD => nodes::FIELD,
        CompletionItemKind::VARIABLE => nodes::VARIABLE,
        CompletionItemKind::INTERFACE => nodes::INTERFACE,
        CompletionItemKind::PROPERTY => nodes::PROPERTY,
        CompletionItemKind::ENUM | CompletionItemKind::ENUM_MEMBER => nodes::ENUM,
        CompletionItemKind::SNIPPET => nodes::TEMPLATE,
        CompletionItemKind::FILE => file_types::ANY_TYPE,
        CompletionItemKind::FOLDER => nodes::FOLDER,
        CompletionItemKind::CONSTANT => nodes::CONSTANT,
        CompletionItemKind::STRUCT => file_types::JSON_OBJECT,
        CompletionItemKind::TYPE_PARAMETER => nodes::TYPE,
        CompletionItemKind::COLOR => actions::COLORS,
        _ => return None,
    })
}

pub fn shown_documentation(found: jolt_lsp::Documentation) -> jolt_ui::documentation_pane::Documentation {
    let jolt_lsp::Documentation { path, definition, language, description, markdown } = found;
    jolt_ui::documentation_pane::Documentation { path, definition, language, description, markdown, ..Default::default() }
}

/// `crashBudgetAllows`: counts a crash, and says whether there were few enough lately.
fn may_restart(crashes: &mut Vec<Instant>, now: Instant) -> bool {
    crashes.retain(|crash| now.duration_since(*crash) < RESTART_WINDOW);
    crashes.push(now);
    crashes.len() <= MAX_RESTARTS
}

/// Runs a command that installs a server. False if the user stopped it.
fn run_installer(command: &Command, root: &Path, stopped: impl Fn() -> bool) -> anyhow::Result<bool> {
    let output = tempfile::NamedTempFile::new()?;
    let mut process = std::process::Command::new(&command.program);
    process.args(&command.args).envs(jolt_env::variables()).envs(command.env.iter().map(|(name, value)| (name, value)));
    process.current_dir(root).stdin(Stdio::null()).stdout(output.reopen()?).stderr(output.reopen()?);
    let mut process = jolt_env::without_console(&mut process).spawn()?;
    let status = loop {
        if let Some(status) = process.try_wait()? {
            break status;
        }
        if stopped() {
            jolt_env::kill_tree(&mut process)?;
            process.wait()?;
            return Ok(false);
        }
        std::thread::sleep(INSTALL_POLL);
    };
    if status.success() {
        return Ok(true);
    }
    let text = std::fs::read(output.path()).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    log::warn!("{} ended with {status}: {text}", command.program);
    let last = text.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    anyhow::bail!("{} ended with {status}: {last}", program_name(&command.program))
}

fn program_name(program: &str) -> String {
    Path::new(program).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether a file name fits a pattern like `*.rs`, in which `*` stands for any text.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(name) = name.strip_prefix(start) else { return false };
    (0..=name.len()).filter(|at| name.is_char_boundary(*at)).any(|at| matches_pattern(rest, &name[at..]))
}

/// Files of JSON with comments, beyond those named after a tool's `rc` file.
const COMMENTED_JSON: &[&str] =
    &["api-extractor.json", "babel.config.json", "devcontainer.json", ".devcontainer.json", "language-configuration.json", "tslint.json"];

/// `LspClientDescriptor.getLanguageId`.
fn language_id(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if name.ends_with(".blade.php") {
        return "blade".into();
    }
    // gopls's names for them.
    if matches!(name.as_str(), "go.mod" | "go.sum" | "go.work") {
        return name;
    }
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // Tools that read these allow comments in them.
    let with_comments = name.starts_with("tsconfig") || name.starts_with("jsconfig") || name.ends_with("rc.json");
    if extension == "json" && (with_comments || COMMENTED_JSON.contains(&name.as_str())) {
        return "jsonc".into();
    }
    // What a name such as `.bashrc` says about its language.
    match name.as_str() {
        ".babelrc" | ".swcrc" | ".eslintrc" => return "jsonc".into(),
        name if name.starts_with('.') && name.ends_with("rc") && !name.contains("sh") => return "json".into(),
        name if name.starts_with(".bash") || name == ".profile" => return "shellscript".into(),
        _ => {}
    }
    let id = match extension.as_str() {
        // IntelliJ sends the extension, which rust-analyzer happens to accept; the protocol says this.
        "rs" => "rust",
        "h" | "cc" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "inl" | "ipp" | "tpp" | "cppm" | "ixx" => "cpp",
        "js" | "cjs" | "mjs" => "javascript",
        "jsx" => "javascriptreact",
        "ts" | "cts" | "mts" => "typescript",
        "tsx" => "typescriptreact",
        "fs" | "fsx" => "fsharp",
        "pcss" => "postcss",
        "phtml" => "php",
        "htm" | "xhtml" => "html",
        "webmanifest" => "json",
        "sh" | "bash" => "shellscript",
        "yml" => "yaml",
        "pug" => "jade",
        "py" => "python",
        "rb" => "ruby",
        "tpl" => "smarty",
        _ => return extension,
    };
    id.into()
}

/// The text without a terminal's color codes (`AnsiEscapeDecoder`).
fn without_escapes(text: &str) -> String {
    let mut rest = text;
    let mut plain = String::with_capacity(text.len());
    while let Some((before, after)) = rest.split_once("\u{1b}[") {
        plain.push_str(before);
        rest = after.trim_start_matches(|c: char| !('@'..='~').contains(&c));
        rest = rest.get(1..).unwrap_or_default();
    }
    plain + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(matches_pattern("*.rs", "main.rs"));
        assert!(matches_pattern("*.rs", ".rs"));
        assert!(!matches_pattern("*.rs", "main.rst"));
        assert!(matches_pattern("go.mod", "go.mod"));
        assert!(!matches_pattern("go.mod", "cargo.mod"));
        assert!(matches_pattern("a*b*", "aéxb"));
    }

    #[test]
    fn language_ids() {
        let id = |path| language_id(Path::new(path));
        assert_eq!(id("/a/Main.RS"), "rust");
        assert_eq!(id("/a/x.blade.php"), "blade");
        assert_eq!(id("/a/x.tsx"), "typescriptreact");
        assert_eq!(id("/a/x.go"), "go");
        assert_eq!(id("/a/go.mod"), "go.mod");
        assert_eq!(id("/a/Makefile"), "");
        assert_eq!(id("/a/package.json"), "json");
        assert_eq!(id("/a/tsconfig.build.json"), "jsonc");
        assert_eq!(id("/a/.prettierrc"), "json");
        assert_eq!(id("/a/.bashrc"), "shellscript");
        assert_eq!(id("/a/ci.yml"), "yaml");
        assert_eq!(id("/a/x.scss"), "scss");
    }

    #[test]
    fn crashing_servers_are_given_up() {
        let start = Instant::now();
        let mut crashes = Vec::new();
        let restarts = [0, 1, 2, 3].map(|second| may_restart(&mut crashes, start + Duration::from_secs(second)));
        assert_eq!(restarts, [true, true, true, false]);
        assert!(may_restart(&mut crashes, start + RESTART_WINDOW + Duration::from_secs(2)));
    }

    #[test]
    fn messages_lose_their_colors() {
        assert_eq!(without_escapes("a \u{1b}[1;31mred\u{1b}[0m b"), "a red b");
        assert_eq!(without_escapes("cut \u{1b}[1"), "cut ");
    }

    #[cfg(unix)]
    #[test]
    fn installers() {
        let run = |script: &str, stop: bool| {
            let command = Command { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], env: Vec::new() };
            run_installer(&command, Path::new("/"), || stop)
        };
        assert!(run("exit 0", false).unwrap());
        assert!(!run("exec sleep 30", true).unwrap());
        let error = run("echo one; echo two >&2; exit 3", false).unwrap_err().to_string();
        assert!(error.starts_with("sh ended with") && error.ends_with(": two"), "{error}");
    }
}
