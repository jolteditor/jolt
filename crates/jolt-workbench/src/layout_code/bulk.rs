// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/actions/AbstractLayoutCodeProcessor.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/FileRecursiveIterator.kt
// - platform/vcs-impl/lang/src/com/intellij/codeInsight/actions/VcsFacadeImpl.java

//! Reformats several files, or those in a folder, or optimizes their imports, while the window waits for it. Nothing is
//! changed before all of it is done or cancelled: what is done by then becomes one step to undo.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui::{App, AppContext as _, AsyncWindowContext, Context, Entity, WeakEntity, Window};
use jolt_editor::Document;
use jolt_protocol::{ListSearchedFiles, SearchScope, SearchedFiles};
use jolt_text::file_mask::FileMask;
use jolt_ui::notification_balloon::{Notification, NotificationType, escape_html};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::edits::{Edits, edits_of};
use super::{Part, Step, lay_out};
use crate::editor_area::{EditorArea, FileChanges};
use crate::find_files::scope_of;
use crate::language_servers::{LanguageServers, Loans, MESSAGES};
use crate::main_menu::message;
use crate::workbench::Workbench;
use crate::workbench::modal_progress::ModalProgress;
use crate::workers::{self, ProjectWorker};

const APPLICATION: &str = "messages.ApplicationBundle";
/// How many files the servers are asked about at once.
const AT_ONCE: usize = 8;
/// How often to look whether the servers are ready.
const POLL: Duration = Duration::from_millis(50);
/// How long a server that has started must have nothing to do: it says only after its start that it reads the project.
const QUIET: Duration = Duration::from_millis(500);
/// How many of the files that failed the notification names.
const NAMED_FAILURES: usize = 5;

/// What of the project to change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Files(Vec<MachinePathBuf>),
    Folder(MachinePathBuf),
}

impl Target {
    /// Of what is selected in a view; none for several things with a folder among them (`isActionAvailable`).
    pub fn of(paths: &[MachinePathBuf], cx: &App) -> Option<Self> {
        match paths {
            [folder] if crate::files::is_folder(folder, cx) => Some(Self::Folder(folder.clone())),
            [] => None,
            files => files.iter().all(|path| crate::files::is_file(path, cx)).then(|| Self::Files(files.to_vec())),
        }
    }
}

pub(super) struct Run {
    /// The action it is for.
    pub action: Step,
    pub optimizes_imports: bool,
    pub cleans_up: bool,
    pub target: Target,
    /// Whether to take what is in a folder's own folders too.
    pub with_subfolders: bool,
    /// Only what isn't the same in version control.
    pub only_changes: bool,
    pub mask: Option<String>,
    /// The scope that they have to be in.
    pub scope: Option<SearchScope>,
}

impl Run {
    /// An action that does nothing else.
    pub fn of(action: Step, target: Target) -> Self {
        Self {
            action,
            optimizes_imports: action == Step::OptimizeImports,
            cleans_up: false,
            target,
            with_subfolders: true,
            only_changes: false,
            mask: None,
            scope: None,
        }
    }

    fn steps(&self) -> Vec<Step> {
        let steps = [
            (Step::OptimizeImports, self.optimizes_imports),
            (Step::CleanUp, self.cleans_up),
            (Step::Reformat, self.action == Step::Reformat),
        ];
        steps.into_iter().filter(|(_, does)| *does).map(|(step, _)| step).collect()
    }

    /// The project's files to look at (`collectFiles`).
    async fn files(self, worker: ProjectWorker) -> Vec<MachinePathBuf> {
        let project = worker.machine().path(&worker.folder());
        let list = async |scope: SearchScope| {
            let files = worker.ask(ListSearchedFiles { scope }).await.unwrap_or_default();
            files.iter().map(|path| worker.machine().path(path)).collect::<Vec<_>>()
        };
        let (mut files, folder) = match self.target {
            Target::Files(files) => (files, None),
            Target::Folder(folder) => {
                let scope = match self.only_changes {
                    true => scope_of(&folder, &folder, SearchedFiles::Changed),
                    false => scope_of(&folder, &project, SearchedFiles::Subdirectories),
                };
                (list(scope).await, Some(folder))
            }
        };
        if let Some(folder) = folder.filter(|_| !self.with_subfolders) {
            files.retain(|file| file.parent() == Some(&folder));
        }
        // `ProjectUtil.isProjectOrWorkspaceFile`.
        let settings = project.join(".idea");
        files.retain(|file| !file.starts_with(&settings));
        if let Some(mask) = self.mask {
            let mask = FileMask::new(&mask);
            files.retain(|file| file.file_name().is_some_and(|name| mask.takes(&name.to_string_lossy())));
        }
        if let Some(scope) = self.scope {
            let scope: HashSet<MachinePathBuf> = list(scope).await.into_iter().collect();
            files.retain(|file| scope.contains(file));
        }
        files.sort();
        files.dedup();
        files
    }
}

/// What the steps do to a file.
struct Changed {
    path: MachinePathBuf,
    /// The text that it is done to.
    text: Arc<Document>,
    edits: Edits,
    failure: Option<String>,
}

pub(super) fn run(run: Run, workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
    // The outermost processor's, which is the first one's here (`CommandMerger` keeps the first command's name).
    let name = run.action.name(cx).unwrap_or_default();
    let title = match run.action {
        Step::OptimizeImports => message(super::CODE_INSIGHT, "progress.text.optimizing.imports", &[], cx),
        _ => message("messages.CodeStyleBundle", "reformat.progress.common.text", &[], cx),
    };
    let (servers, editors) = (workbench.language_servers.downgrade(), workbench.editors.clone());
    let work = {
        let editors = editors.clone();
        async move |progress: ModalProgress, cx: &mut AsyncWindowContext| {
            let loans = Loans::default();
            let changed = lay_out_all(run, &servers, &loans, &editors, &progress, cx).await;
            servers.update(cx, |servers, cx| loans.end(servers, cx)).ok();
            changed
        }
    };
    let done = move |workbench: &mut Workbench, changed: Vec<Changed>, window: &mut Window, cx: &mut Context<Workbench>| {
        let (mut files, mut failures) = (Vec::new(), Vec::new());
        for Changed { path, text, edits, failure } in changed {
            failures.extend(failure.map(|failure| (path.clone(), failure)));
            if !edits.is_empty() {
                files.push((path, text, edits));
            }
        }
        let missed = editors.update(cx, |editors, cx| editors.edit_files(&name, files, window, cx));
        failures.extend(missed.into_iter().map(|path| (path, super::CHANGED.to_owned())));
        if !failures.is_empty() {
            let project = workbench.language_servers.read(cx).root().to_path_buf();
            crate::workbench::notify(&cx.weak_entity(), failed(&name, &failures, &project), cx);
        }
    };
    workbench.run_modally(title, work, done, window, cx);
}

/// Says which files could not be changed, and why.
fn failed(name: &str, failures: &[(MachinePathBuf, String)], project: &MachinePath) -> Notification {
    let line = |(path, error): &(MachinePathBuf, String)| {
        let path = path.strip_prefix(project).unwrap_or(path).to_string_lossy();
        format!("{}: {}", escape_html(&path), escape_html(error))
    };
    let mut lines: Vec<_> = failures.iter().take(NAMED_FAILURES).map(line).collect();
    if let Some(more) = failures.len().checked_sub(NAMED_FAILURES).filter(|more| *more > 0) {
        lines.push(format!("and {more} more"));
    }
    let files = if failures.len() == 1 { "1 file".to_owned() } else { format!("{} files", failures.len()) };
    Notification::new(MESSAGES, format!("{name} failed for {files}"), lines.join("<br>"), NotificationType::Error)
}

/// `CodeProcessor.doProcess`.
async fn lay_out_all(
    run: Run,
    servers: &WeakEntity<LanguageServers>,
    loans: &Loans,
    editors: &Entity<EditorArea>,
    progress: &ModalProgress,
    cx: &mut AsyncWindowContext,
) -> Vec<Changed> {
    let text = |key: &str, cx: &mut AsyncWindowContext| {
        cx.update(|_, cx| message(APPLICATION, &format!("bulk.reformat.{key}.progress.text"), &[], cx)).unwrap_or_default()
    };
    let (preparing, processing) = (text("prepare", cx), text("process", cx));
    progress.set(preparing.clone(), "", None);
    let (steps, only_changes) = (run.steps(), run.only_changes);
    let Ok(project) = servers.read_with(cx, |servers, _| servers.root().to_path_buf()) else { return Vec::new() };
    let Ok(worker) = cx.update(|_, cx| workers::of_project(&project, cx)) else { return Vec::new() };
    let listed = run.files(worker);
    let Some(mut files) = progress.unless_cancelled(listed).await else { return Vec::new() };
    if !are_ready(&files, servers, progress, &preparing, cx).await {
        return Vec::new();
    }
    let is_possible = |servers: &LanguageServers, path: &MachinePath, cx: &App| {
        servers.may_change(path, |client| steps.iter().any(|step| step.can(client)), cx)
    };
    if servers.read_with(cx, |servers, cx| files.retain(|path| is_possible(servers, path, cx))).is_err() {
        return Vec::new();
    }
    if files.is_empty() || !are_writable(files.clone(), editors, cx).await {
        return Vec::new();
    }
    let total = files.len();
    progress.set(processing.clone(), "", Some(0.));
    let mut changed = Vec::new();
    let (started, steps) = (std::cell::Cell::new(0), &steps);
    let mut work = futures::stream::iter(files)
        .map(|path| {
            let (mut cx, processing, project, started) = (cx.clone(), &processing, &project, &started);
            async move {
                // `calcRelativeToProjectPath`.
                let shown = path.strip_prefix(project).map(|path| format!("\u{2026}{}{}", std::path::MAIN_SEPARATOR, path.display()));
                progress.set(processing.clone(), shown.unwrap_or_default(), Some(started.get() as f64 / total as f64));
                started.set(started.get() + 1);
                lay_out_file(path, steps, only_changes, servers, loans, editors, &mut cx).await
            }
        })
        .buffer_unordered(AT_ONCE);
    while let Some(Some(file)) = progress.unless_cancelled(work.next()).await {
        changed.extend(file);
    }
    changed
}

/// Starts the servers that the files need, and waits until they have read the project; false if cancelled.
async fn are_ready(
    files: &[MachinePathBuf],
    servers: &WeakEntity<LanguageServers>,
    progress: &ModalProgress,
    text: &str,
    cx: &mut AsyncWindowContext,
) -> bool {
    let Ok(needed) = servers.update(cx, |servers, cx| servers.start_for(files, cx)) else { return false };
    let mut busy_until = None;
    loop {
        if progress.is_cancelled() {
            return false;
        }
        match servers.read_with(cx, |servers, _| servers.busy(&needed)) {
            Ok(Some(name)) => {
                progress.set(text.to_owned(), name, None);
                busy_until = Some(Instant::now());
            }
            Ok(None) if busy_until.is_none_or(|until| until.elapsed() >= QUIET) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// Asks about those that are read-only (`ensureFilesWritable`).
async fn are_writable(files: Vec<MachinePathBuf>, editors: &Entity<EditorArea>, cx: &mut AsyncWindowContext) -> bool {
    let (answer, answered) = futures::channel::oneshot::channel();
    let asked = editors.update_in(cx, |editors, window, cx| {
        let then = move |_: &mut EditorArea, result: Result<(), String>, _: &mut Window, _: &mut Context<EditorArea>| {
            answer.send(result.is_ok()).ok();
        };
        editors.read_only_handler(cx.weak_entity()).ensure_writable(files, editors, then, window, cx);
    });
    asked.is_ok() && answered.await.unwrap_or(false)
}

/// Does the steps to a file's text, open in the servers for so long; none if there is nothing to do.
async fn lay_out_file(
    path: MachinePathBuf,
    steps: &[Step],
    only_changes: bool,
    servers: &WeakEntity<LanguageServers>,
    loans: &Loans,
    editors: &Entity<EditorArea>,
    cx: &mut AsyncWindowContext,
) -> Option<Changed> {
    let shown = editors.read_with(cx, |editors, cx| Some(editors.cached_editor(&path)?.read(cx).document().clone()));
    let text = match shown {
        Some(text) => text,
        None => cx.update(|_, cx| crate::editor_area::disk::texts(&path, vec![path.clone()], cx)).ok()?.await.remove(&path)?,
    };
    // `isChangeNotTrackedForFile`.
    let part = if only_changes {
        let base = cx.update(|_, cx| super::base_of(&path, cx)).ok()?.await;
        match base.changes(&text.contents()) {
            FileChanges::NoRepository | FileChanges::Untracked => Part::Whole,
            FileChanges::Some => Part::Changed(base),
            FileChanges::None => return None,
        }
    } else {
        Part::Whole
    };
    if !text.language_features {
        return None;
    }
    servers.update(cx, |servers, _| loans.lend(servers, &path, &text)).ok()?;
    let part_of = |step: Step| if step == Step::OptimizeImports { Part::Whole } else { part.clone() };
    let steps = steps.iter().map(|step| (*step, part_of(*step))).collect();
    // The servers get each step's text, which no editor has.
    let change = |before: &Arc<Document>, edits: &Edits, cx: &mut AsyncWindowContext| {
        let mut after = (**before).clone();
        servers
            .read_with(cx, |servers, _| {
                let clients: Vec<_> = servers.clients_of(&path).collect();
                for (range, text) in edits.iter().rev() {
                    after.replace(range.start, range.end, text);
                    clients.iter().for_each(|client| client.change(&path, range.clone(), text));
                }
            })
            .ok()?;
        Some(Arc::new(after))
    };
    let done = lay_out(servers, &path, text.clone(), steps, |_, before, edits, cx| change(before, edits, cx), cx).await;
    servers.update(cx, |servers, cx| loans.take_back(servers, &path, cx)).ok();
    let done = done?;
    let (before, after) = (text.clone(), done.text);
    let edits = cx.background_spawn(async move {
        if after.same_text(&before) { Vec::new() } else { edits_of(&before.contents(), &after.contents(), &[0..usize::MAX]) }
    });
    let failure = done.failures.into_iter().next().map(|(_, error)| error);
    Some(Changed { path, text, edits: edits.await, failure })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn takes_the_files_asked_for(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let root = MachinePathBuf::from(dunce::canonicalize(folder.path()).unwrap());
        let paths = ["a.rs", "b.py", "sub/c.rs", ".idea/d.rs"].map(|name| root.join(name));
        for path in &paths {
            std::fs::create_dir_all(path.parent().unwrap().as_local().unwrap()).unwrap();
            std::fs::write(path.as_local().unwrap(), "").unwrap();
        }
        let _files = crate::test_support::know(&root, &[""], cx);
        let run = || Run::of(Step::Reformat, Target::Folder(root.clone()));
        let names = |run: Run| -> Vec<String> {
            let worker = cx.update(|cx| workers::of_project(&root, cx));
            let files = crate::test_support::wait(run.files(worker), cx).into_iter();
            files.map(|path| path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect()
        };
        assert_eq!(names(run()), ["a.rs", "b.py", "sub/c.rs"]);
        assert_eq!(names(Run { with_subfolders: false, ..run() }), ["a.rs", "b.py"]);
        assert_eq!(names(Run { mask: Some("*.rs".into()), ..run() }), ["a.rs", "sub/c.rs"]);
        let last = SearchedFiles::These { paths: workers::folders(&paths[2..3]) };
        assert_eq!(names(Run { scope: Some(scope_of(&root, &root, last)), ..run() }), ["sub/c.rs"]);
        assert_eq!(names(Run::of(Step::Reformat, Target::Files(paths[..1].to_vec().into_iter().collect()))), ["a.rs"]);
    }

    #[test]
    fn does_the_imports_first() {
        let run = Run::of(Step::Reformat, Target::Files(Vec::new()));
        assert_eq!(run.steps(), [Step::Reformat]);
        let all = Run { optimizes_imports: true, cleans_up: true, ..run };
        assert_eq!(all.steps(), [Step::OptimizeImports, Step::CleanUp, Step::Reformat]);
        assert_eq!(Run::of(Step::OptimizeImports, Target::Files(Vec::new())).steps(), [Step::OptimizeImports]);
    }

    #[test]
    fn names_the_first_files_that_failed() {
        let failures: Vec<_> = (0..7).map(|index| (MachinePathBuf::from(format!("/p/{index}.rs")), "<no>".to_owned())).collect();
        let one = failed("Reformat Code", &failures[..1], MachinePath::new("/p"));
        assert_eq!((one.title.as_ref(), one.content.as_ref()), ("Reformat Code failed for 1 file", "0.rs: &lt;no&gt;"));
        let all = failed("Reformat Code", &failures, MachinePath::new("/p"));
        assert_eq!(all.title.as_ref(), "Reformat Code failed for 7 files");
        assert!(all.content.ends_with("4.rs: &lt;no&gt;<br>and 2 more"));
    }
}
