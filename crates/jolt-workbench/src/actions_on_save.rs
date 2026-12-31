// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actionsOnSave/impl/ActionsOnSaveFileDocumentManagerListener.kt
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveAction.kt

//! What is done to files once they were saved, by their language servers; they are saved again after it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AsyncWindowContext, Context, Entity, WeakEntity, Window};
use jolt_editor::{Document, Editor};
use jolt_settings::actions_on_save::{ActionsOnSave, ApplicableTypes, FileTypeChoice, TypedAction};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::Base;
use crate::file_type;
use crate::git::Repository;
use crate::language_servers::{LanguageServers, Loans};
use crate::layout_code::base_of;
use crate::layout_code::{Part, Step, lay_out_editor};

/// A file with what to do to it.
struct Work {
    path: MachinePathBuf,
    editor: Entity<Editor>,
    /// Its text when it was saved.
    text: Arc<Document>,
    steps: Vec<Step>,
}

fn is_on(step: Step, actions: &ActionsOnSave, file_type: &str) -> bool {
    match step {
        Step::OptimizeImports => actions.optimize_imports.is_on && actions.optimize_imports.is_for(file_type),
        Step::CleanUp => actions.clean_up,
        Step::Reformat => actions.format.is_on && actions.format.is_for(file_type),
    }
}

impl LanguageServers {
    /// Does what the project's settings say to files that were just saved, one after another (`runActionsOnSave`).
    pub(crate) fn act_on_save(&self, saved: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let actions = ActionsOnSave::of(self.root());
        // `FormatOnSaveAction`: only in a project with version control (`VcsFacade.hasActiveVcss`).
        let only_changed_lines = actions.only_changed_lines && Repository::discover(self.root(), cx).is_some();
        let editors = self.editors().read(cx);
        let work = saved.iter().filter(|path| path.starts_with(self.root()) && !editors.is_excluded(path)).filter_map(|path| {
            let file_type = file_type::of_file(path).name;
            let steps = [Step::OptimizeImports, Step::CleanUp, Step::Reformat].into_iter();
            let steps = steps.filter(|step| is_on(*step, &actions, file_type) && self.can_change(path, |client| step.can(client), cx));
            let steps: Vec<_> = steps.collect();
            let editor = editors.cached_editor(path).filter(|_| !steps.is_empty())?;
            let text = editor.read(cx).document().clone();
            Some(Work { path: path.clone(), editor, text, steps })
        });
        let work: Vec<_> = work.collect();
        let work: Vec<_> = work.into_iter().map(|work| (only_changed_lines.then(|| base_of(&work.path, cx)), work)).collect();
        if work.is_empty() {
            return;
        }
        let loans = Rc::new(Loans::default());
        let lent = loans.clone();
        let done = cx.spawn_in(window, async move |this, cx| {
            for (base, work) in work {
                let path = work.path.clone();
                let base = match base {
                    Some(base) => Some(base.await),
                    None => None,
                };
                if act_on(&this, &loans, work, base, cx).await.is_none() {
                    log::debug!("{}: edited before the actions on save were done", path.display());
                }
            }
        });
        let title = ActionTexts::message("messages.IdeBundle", "actions.on.save.background.progress", &[], cx).unwrap_or_default();
        let ended = self.wait_for(&title, done, cx);
        cx.spawn(async move |this, cx| {
            ended.await;
            this.update(cx, |servers, cx| lent.end(servers, cx)).ok();
        })
        .detach();
    }
}

/// Does all to one file, as one step to undo in its editor, and saves it (`runDocumentUpdatingActionsOnSaveAndSaveDocument`);
/// none if it was edited meanwhile, which ends it.
async fn act_on(
    servers: &WeakEntity<LanguageServers>,
    loans: &Loans,
    work: Work,
    base: Option<Base>,
    cx: &mut AsyncWindowContext,
) -> Option<()> {
    let Work { path, editor, text, steps } = work;
    let part = |step: Step| base.clone().filter(|_| step == Step::Reformat).map_or(Part::Whole, Part::Changed);
    let steps = steps.into_iter().map(|step| (step, part(step))).collect();
    // The servers know only the files in tabs, but others are saved too, as after Replace in Files.
    servers.update(cx, |servers, _| loans.lend(servers, &path, &text)).ok()?;
    let done = lay_out_editor(servers, &path, &editor, text.clone(), steps, None, cx).await;
    servers.update(cx, |servers, cx| loans.take_back(servers, &path, cx)).ok()?;
    let done = done?;
    for (step, error) in &done.failures {
        // Code that has errors isn't formatted, mostly.
        let level = if *step == Step::Reformat { log::Level::Info } else { log::Level::Warn };
        log::log!(level, "{}: {step:?} failed on save: {error}", path.display());
    }
    if done.text.same_text(&text) {
        return Some(());
    }
    let editors = servers.read_with(cx, |servers, _| servers.editors().clone()).ok()?;
    cx.update(|window, cx| {
        let is_same = editor.read(cx).document().same_text(&done.text);
        is_same.then(|| editors.update(cx, |editors, cx| editors.save_again(&path, window, cx)))
    })
    .ok()?
}

/// The types of files for which some server has the action, as far as is known: one that doesn't run may have it.
fn applicable_types(root: &MachinePath, action: TypedAction, cx: &App) -> Vec<FileTypeChoice> {
    let step = match action {
        TypedAction::Format => Step::Reformat,
        TypedAction::OptimizeImports => Step::OptimizeImports,
    };
    let project = crate::OpenProjects::at(root, cx).and_then(|project| project.parts.as_ref()?.language_servers.upgrade());
    let Some(servers) = project.as_ref().map(|servers| servers.read(cx)) else { return Vec::new() };
    let types = file_type::all().into_iter().filter(|file_type| servers.may_serve(file_type, |client| step.can(client)));
    types
        .map(|found| FileTypeChoice { name: found.name, text: found.display_name.into(), icon: crate::file_type::icon_of(found).into() })
        .collect()
}

/// Tells the settings which types of files there are to choose from.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(ApplicableTypes(std::rc::Rc::new(applicable_types)));
}
