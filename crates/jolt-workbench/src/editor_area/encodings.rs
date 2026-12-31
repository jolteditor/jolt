// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/ChangeFileEncodingAction.java
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/EncodingUtil.java
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/IncompatibleEncodingDialog.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AddBomAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/RemoveBomAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/EncodingPanel.java
// - platform/lang-impl/src/com/intellij/codeInspection/LossyEncodingInspection.java
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigEncodingInspection.kt

//! Reading and writing an open file in another encoding: the popup, its questions and the banners over a file in a wrong one.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyWindowHandle, App, Context, SharedString, Window, px};
use jolt_editor::charset::Charset;
use jolt_editor::document::FileFormat;
use jolt_editor::{ContextAction, Diagnostic, Document, FileProblem, Severity};
use jolt_settings::encoding_choice::{Refusal, Safety, Subject, Target, chosen, message, refuses_to_convert, refuses_to_reload};
use jolt_settings::encodings::{self, Encodings};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_ui::list_popup::{ListEntry, ListItem, PopupChain};
use jolt_ui::notification_balloon::{Notification, NotificationType};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::popup_window;
use jolt_ui::title_panel::TitlePanel;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::file_dialogs::{CANCEL_ORDER, south_order};
use super::file_steps::{Done, FileStep};
use super::files::Stored;
use super::{EditorArea, EditorTab, storage};
use crate::file_path_popup::PopupPlace;

/// How a file got another encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Changing {
    /// Neither its bytes nor its text are others.
    Neither,
    /// It was read again (`EncodingUtil.reloadIn`).
    Reload,
    /// Its text was written again (`EncodingUtil.saveIn`).
    Convert,
}

/// A file's change of encoding, to be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EncodingChange {
    pub path: MachinePathBuf,
    old: Charset,
    new: Charset,
    changing: Changing,
}

/// A file with unsaved changes that is to be read in another encoding, once the user gives them up.
pub(super) struct Reloading {
    charset: Charset,
    /// To be undone afterwards, unless it undoes something itself.
    change: Option<EncodingChange>,
}

type Fix = fn(&mut EditorArea, &MachinePath, &mut Window, &mut Context<EditorArea>);

/// What is wrong with the encoding of a file, and what can be done about it.
struct EncodingProblem {
    severity: Severity,
    text: SharedString,
    fixes: Vec<(SharedString, Fix)>,
}

/// Where the popup goes.
pub(crate) enum EncodingsPlace {
    /// Above the widget of the status bar whose top left corner this is.
    Widget(gpui::Point<gpui::Pixels>),
    At(PopupPlace),
    /// The same from a fix, which gives the popup no title.
    Fix(PopupPlace),
}

impl EditorArea {
    /// Goes on with the file as the actions on its encoding see it; none if it has no text.
    fn with_encoding_subject(
        &mut self,
        path: &MachinePath,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<Subject>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let own = path.to_owned();
        self.with_document(path, window, cx, move |this, editor, window, cx| {
            let text = editor.map(|editor| editor.read(cx).document().clone());
            let state = this.entry(&own).and_then(|entry| entry.file.as_ref());
            let subject = text.zip(state).map(|(text, state)| Subject {
                path: own,
                bytes: state.bytes().into_owned(),
                format: state.format,
                detected: state.detected,
                declared: state.declared(&text),
                text,
            });
            then(this, subject, window, cx);
        });
    }

    /// The popup with the encodings for a file (`ChangeFileEncodingAction.createPopup`), which the status bar's widget has with the
    /// actions on the byte order mark (`EncodingPanelActions`).
    pub(crate) fn show_encodings(&mut self, path: &MachinePath, place: EncodingsPlace, window: &mut Window, cx: &mut Context<Self>) {
        self.with_encoding_subject(path, window, cx, |this, subject, window, cx| {
            if let Some(subject) = subject.filter(|subject| subject.refusal().is_none()) {
                this.show_encodings_for(subject, place, window, cx);
            }
        });
    }

    fn show_encodings_for(&mut self, subject: Subject, place: EncodingsPlace, window: &mut Window, cx: &mut Context<Self>) {
        let (subject, root) = (Rc::new(subject), self.root.clone());
        let mut marks = Vec::new();
        if matches!(place, EncodingsPlace::Widget(_)) {
            let shown = [("RemoveBom", subject.format.bom), ("AddBom", subject.format.can_have_bom())];
            let shown = shown.into_iter().filter(|(_, shows)| *shows);
            marks.extend(shown.map(|(id, _)| ListEntry::Item(ListItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default()))));
            marks.push(ListEntry::Separator);
        }
        let has_title = !matches!(place, EncodingsPlace::Fix(_));
        let target = Target::File(subject.clone());
        let entries = move |group: Option<&str>, cx: &App| {
            let marks = marks.iter().filter(|_| group.is_none()).cloned();
            jolt_ui::list_popup::trim_separators(marks.chain(target.entries(group, Some(&root), cx)).collect())
        };
        let bounds = window.bounds();
        let screen = popup_window::allowed_bounds(window, cx);
        let origin = move |size: gpui::Size<f32>, cx: &App| match place {
            EncodingsPlace::Widget(at) => popup_window::over(bounds.origin + at, size, cx),
            EncodingsPlace::At(place) | EncodingsPlace::Fix(place) => {
                let below = bounds.origin + place.position;
                let title = if has_title { TitlePanel::height(cx) } else { 0. };
                match place.above {
                    Some(line) => popup_window::best_place(below, bounds.origin.y + px(line), size, title, screen, cx),
                    None => below,
                }
            }
        };
        let (area, main_window) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, cx: &mut App| {
            let (area, subject) = (area.clone(), subject.clone());
            // Once the popup's windows are gone.
            cx.defer(move |cx| {
                let choose = |window: &mut Window, cx: &mut App| {
                    area.update(cx, |area, cx| match id.as_ref() {
                        "AddBom" => {
                            let add = |format| FileFormat { bom: true, ..format };
                            area.change_formats(vec![subject.path.clone()], add, window, cx, |_, _, _, _| {});
                        }
                        "RemoveBom" => area.remove_boms(vec![subject.path.clone()], window, cx),
                        id => {
                            if let Some(Some(charset)) = chosen(id) {
                                let main_window = window.window_handle();
                                area.choose_encoding(&subject, charset, main_window, |_, _, _, _| {}, window, cx);
                            }
                        }
                    })
                    .ok();
                };
                main_window.update(cx, |_, window, cx| choose(window, cx)).ok();
            });
        };
        let title = has_title.then(|| message("action.presentation.EncodingPanel.text", &[], cx));
        PopupChain::open_groups_at(title, entries, origin, window, choose, cx);
    }

    /// `ChangeFileEncodingAction.chosen`: gives the file that encoding, after asking how over the window `over` if that isn't all the
    /// same. `done` hears whether it was agreed to.
    fn choose_encoding(
        &mut self,
        subject: &Rc<Subject>,
        charset: Charset,
        over: AnyWindowHandle,
        done: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (reloading, converting) = (subject.reloading(charset), subject.converting(charset));
        if reloading == Safety::Absolutely && converting == Safety::Absolutely {
            self.change_encoding(subject, charset, Changing::Neither, window, cx);
            return done(self, true, window, cx);
        }
        let area = cx.weak_entity();
        let main_window = window.window_handle();
        let asked = subject.clone();
        let then = move |changing: Option<Changing>, cx: &mut App| {
            cx.defer(move |cx| {
                let change = |area: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    if let Some(changing) = changing {
                        area.change_encoding(&asked, charset, changing, window, cx);
                    }
                    done(area, changing.is_some(), window, cx);
                };
                main_window.update(cx, |_, window, cx| area.update(cx, |area, cx| change(area, window, cx)).ok()).ok();
            });
        };
        let subject = subject.clone();
        // Another window can't be updated while this one is.
        cx.defer(move |cx| {
            over.update(cx, |_, window, cx| ask_how(subject, charset, [reloading, converting], then, main_window, window, cx)).ok();
        });
    }

    /// `changeTo`: the change itself, as one that is undone after a question.
    fn change_encoding(&mut self, subject: &Subject, charset: Charset, changing: Changing, window: &mut Window, cx: &mut Context<Self>) {
        let change = EncodingChange { path: subject.path.clone(), old: subject.format.charset, new: charset, changing };
        self.set_encoding(change.clone(), charset, Some(change), window, cx);
    }

    /// Undoes or redoes a change of encoding, once what else its command did is done (`GlobalUndoableAction` with an `invokeLater`).
    pub(super) fn repeat_encoding_change(&mut self, change: &EncodingChange, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let change = change.clone();
        cx.defer_in(window, move |this, window, cx| {
            let charset = if redo { change.new } else { change.old };
            this.set_encoding(change, charset, None, window, cx);
        });
    }

    /// Gives the file of `change` the encoding `charset` in the way `change` did it; `made` is to be undone afterwards.
    fn set_encoding(
        &mut self,
        change: EncodingChange,
        charset: Charset,
        made: Option<EncodingChange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = change.path;
        match change.changing {
            Changing::Neither => {
                self.keep_encoding(&path, charset, cx);
                if let Some(state) = self.entry_mut(&path).and_then(|tab| tab.file.as_mut()) {
                    state.original = state.original.with_charset(charset);
                    state.format = state.format.with_charset(charset);
                }
                self.encoding_changed(made, cx);
            }
            Changing::Reload => {
                self.reloading.insert(path.clone(), Reloading { charset, change: made });
                // A file with changes is read again once the user agrees.
                if self.entry(&path).is_some_and(EditorTab::dirty) {
                    self.queue_conflict(Stored::Disk(path), window, cx);
                } else {
                    self.replace(&path, window, cx);
                }
            }
            Changing::Convert => {
                self.once_saved(path.clone(), window, cx, move |this, is_saved, window, cx| {
                    if !is_saved {
                        return;
                    }
                    let target = path.clone();
                    let convert = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
                        if answer.is_ok() {
                            this.convert(&path, charset, made, window, cx);
                        } else if let Some(editor) = this.cached_editor(&path) {
                            let text = message("dialog.message.cannot.save.the.file.0", &[&path.to_string_lossy()], cx);
                            editor.update(cx, |editor, cx| editor.error_hint(text, cx));
                        }
                    };
                    this.read_only_handler(cx.weak_entity()).ensure_writable(vec![target], this, convert, window, cx);
                });
            }
        }
    }

    /// `EncodingUtil.saveIn`, of a file that can be written and has no other changes.
    fn convert(&mut self, path: &MachinePath, charset: Charset, made: Option<EncodingChange>, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_encoding(path, charset, cx);
        let dir = self.recovery_dir.clone();
        let Some(tab) = self.entry_mut(path) else { return };
        let Some(state) = tab.file.as_mut() else { return };
        state.format = state.format.with_charset(charset);
        tab.preview = false;
        tab.record(dir.as_deref(), cx);
        let path = path.to_owned();
        self.save_then(vec![Stored::Disk(path.clone())], window, cx, move |this, saved, window, cx| {
            if let Some((_, error)) = saved.failures.first() {
                let title = message("dialog.title.error.writing.file", &[], cx);
                return crate::dialogs::show_error(&title, error.clone(), &["OK"], window, |_, _| {}, cx);
            }
            // The file wasn't written by its document, which is read again therefore (`FileDocumentManagerImpl.contentsChanged`)
            // and shows what became of the characters that the encoding lacks.
            let text = this.cached_editor(&path).map(|editor| editor.read(cx).document().contents());
            let has_lost = text.is_some_and(|text| !charset.unmappable(&text).is_empty());
            if has_lost && saved.is_complete() {
                this.replace(&path, window, cx);
            }
            this.encoding_changed(made, cx);
        });
    }

    /// `EncodingProjectManager.setEncoding`.
    fn keep_encoding(&mut self, path: &MachinePath, charset: Charset, cx: &mut Context<Self>) {
        encodings::change(&self.root, |encodings| _ = encodings.files.insert(path.to_owned(), charset));
        self.reload_line_status_base(path, cx);
    }

    fn encoding_changed(&mut self, made: Option<EncodingChange>, cx: &mut Context<Self>) {
        if let Some(change) = made {
            let name = change.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let name = message("change.encoding.command.name", &[&name], cx);
            self.run_command(&name, true, Done { command: None, steps: vec![FileStep::Encoding(change)] }, Vec::new(), None, cx);
        }
        cx.notify();
    }

    /// Before a file is read again: takes the encoding it is to be read in, if it is read again for that
    /// (`FileDocumentManagerListener.beforeFileContentReload`).
    pub(super) fn before_reload(&mut self, path: &MachinePath, cx: &mut Context<Self>) -> Option<Reloading> {
        let reloading = self.reloading.remove(path)?;
        self.keep_encoding(path, reloading.charset, cx);
        Some(reloading)
    }

    pub(super) fn after_reload(&mut self, reloading: Option<Reloading>, cx: &mut Context<Self>) {
        if let Some(reloading) = reloading {
            self.encoding_changed(reloading.change, cx);
        }
    }

    /// `RemoveBomAction`, for files; those in UTF-16 need theirs (`CharsetToolkit.getMandatoryBom`).
    pub(crate) fn remove_boms(&mut self, paths: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let plain = |format: FileFormat| FileFormat { bom: format.charset.mandatory_bom().is_some() && format.bom, ..format };
        self.change_formats(paths, plain, window, cx, |_, formats, window, cx| {
            let mandatory = formats.iter().filter(|(_, format)| format.bom);
            let mandatory: Vec<_> =
                mandatory.map(|(path, _)| path.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
            if mandatory.is_empty() {
                return;
            }
            let count = mandatory.len().to_string();
            let title = message("notification.title.was.unable.to.remove.bom.in", &[&count], cx);
            let content = message("notification.content.mandatory.bom.br", &[&count, &mandatory.join("<br/>    ")], cx);
            crate::workbench::notify(window, Notification::new("Failed to remove BOM", title, content, NotificationType::Error), cx);
        });
    }

    /// Whether a file is in a wrong encoding, which it can still be read again in another
    /// (`LossyEncodingInspection.checkFileLoadedInWrongEncoding`), and whether in another than `.editorconfig` asks for.
    pub(super) fn has_encoding_banner(&self, tab: &EditorTab, cx: &App) -> bool {
        self.wrong_encoding(tab, cx).is_some() || self.unasked_encoding(tab, cx).is_some()
    }

    /// Has the editors that are shown tell of the characters that their files' encodings lack, and count these problems
    /// (`LossyEncodingInspection`).
    pub(super) fn check_encodings(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            let is_shown = |side: usize| self.selected(side) == Some(index);
            let super::TabContent::Editor(editor) = &tab.content else { continue };
            if !tab.is_file() || !std::iter::once(tab.side).chain(tab.mirrors.keys().copied()).any(is_shown) {
                continue;
            }
            let is_wrong = self.wrong_encoding(tab, cx).is_some();
            let banners = self.problems_of(tab, cx);
            let area = cx.weak_entity();
            let path = tab.path.clone();
            let action = |severity: Severity, text: SharedString, run: Fix| {
                let (area, path) = (area.clone(), path.clone());
                let run = move |window: &mut Window, cx: &mut App| _ = area.update(cx, |area, cx| run(area, &path, window, cx));
                ContextAction { fixes: Some(severity), ..ContextAction::new(text, run) }
            };
            let problems = || {
                let problem = |problem: &EncodingProblem| FileProblem {
                    severity: problem.severity,
                    fixes: problem.fixes.iter().map(|(text, run)| action(problem.severity, text.clone(), *run)).collect(),
                };
                banners.iter().map(problem).collect::<Vec<_>>()
            };
            let change = action(
                Severity::Warning,
                inspection_message("change.encoding.fix.family.name", &[], cx),
                EditorArea::choose_other_encoding,
            );
            let text = editor.read(cx).document().clone();
            let shows = editor.read(cx).highlight_level().shows(Severity::Warning);
            let editors = self.editors_of(&tab.path);
            for editor in &editors {
                let problems = problems();
                editor.update(cx, |editor, cx| editor.set_file_problems(problems, cx));
            }
            let Some(state) = self.tabs[index].file.as_mut() else { continue };
            let charset = state.declared(&text).unwrap_or(state.format.charset);
            if state.checked.as_ref().is_some_and(|(of, by, _)| Arc::ptr_eq(of, &text) && *by == charset) {
                continue;
            }
            let compared = text.clone();
            let found = async move |cx: &mut gpui::AsyncApp| {
                if is_wrong || charset.is_unicode() || !shows {
                    return Vec::new();
                }
                cx.background_executor().timer(CHECK_DELAY).await;
                cx.background_executor().spawn(async move { lacking(&compared, charset) }).await
            };
            let of = text.clone();
            let checking = cx.spawn(async move |_, cx| {
                let found = found(cx).await;
                cx.update(|cx| {
                    let message: SharedString = inspection_message("unsupported.character.for.the.charset", &[charset.name()], cx);
                    // `DaemonTooltipWithActionRenderer.getHtmlForProblemWithLink`: what is left of an inspection's link to its
                    // description is the space before it.
                    let tooltip: SharedString = format!("{message} ").into();
                    for editor in editors.iter().filter(|editor| Arc::ptr_eq(editor.read(cx).document(), &of)).collect::<Vec<_>>() {
                        let problem = |range: &std::ops::Range<usize>| Diagnostic {
                            range: range.clone(),
                            severity: Severity::Warning,
                            tag: None,
                            tooltip: tooltip.clone(),
                            message: message.clone(),
                        };
                        let problems = found.iter().map(problem).collect();
                        editor.update(cx, |editor, cx| editor.set_own_diagnostics(problems, change.clone(), cx));
                    }
                });
            });
            if let Some(state) = self.tabs[index].file.as_mut() {
                state.checked = Some((text, charset, checking));
            }
        }
    }

    fn wrong_encoding(&self, tab: &EditorTab, cx: &App) -> Option<Charset> {
        let state = tab.file.as_ref().filter(|state| state.misread.is_some() && !tab.dirty())?;
        let super::TabContent::Editor(editor) = &tab.content else { return None };
        if !editor.read(cx).highlight_level().shows(Severity::Warning) {
            return None;
        }
        let declared = state.declared(editor.read(cx).document());
        refuses_to_reload(&tab.path, declared, state.detected).is_none().then_some(state.format.charset)
    }

    /// The encoding `.editorconfig` asks for, if the file is in another that isn't told by its type or its text.
    fn unasked_encoding(&self, tab: &EditorTab, cx: &App) -> Option<Charset> {
        let super::TabContent::Editor(editor) = &tab.content else { return None };
        let state = tab.file.as_ref().filter(|_| editor.read(cx).highlight_level().shows(Severity::Warning))?;
        let text = editor.read(cx).document();
        let (asked, _) = text.wanted_encoding().filter(|(asked, _)| *asked != state.format.charset)?;
        let is_fixed = refuses_to_convert(&tab.path, state.declared(text)).is_some();
        let is_writable = tab.stamp.is_some_and(|stamp| !stamp.is_read_only);
        (!is_fixed && is_writable && text.len_chars() > 0 && !encodings::ignores_asked(&tab.path)).then_some(asked)
    }

    /// The problems that these inspections find in a file.
    fn problems_of(&self, tab: &EditorTab, cx: &App) -> Vec<EncodingProblem> {
        let mut problems = Vec::new();
        if let Some(wrong) = self.wrong_encoding(tab, cx) {
            let text = ActionTexts::message("messages.LangBundle", "inspection.lossy.encoding.description", &[wrong.name()], cx);
            let mut fixes: Vec<(SharedString, Fix)> = Vec::new();
            // `getFixes`: the system's encoding, if the file is in it.
            let system = encodings::system();
            if wrong != system && tab.file.as_ref().is_some_and(|state| state.fits_system) {
                let text = |key: &str| inspection_message(key, &[system.name()], cx);
                fixes.push((text("reload.file.encoding.family.name"), |area, path, window, cx| {
                    area.with_encoding_subject(path, window, cx, |area, subject, window, cx| {
                        if let Some(subject) = subject {
                            area.change_encoding(&subject, encodings::system(), Changing::Reload, window, cx);
                        }
                    });
                }));
                fixes.push((text("set.project.encoding.family.name"), |area, _, window, cx| {
                    area.set_project_encoding(Some(encodings::system()), window, cx);
                }));
            }
            fixes.push((inspection_message("reload.in.another.encoding.text", &[], cx), Self::reload_in_other_encoding));
            problems.push(EncodingProblem { severity: Severity::Error, text: text.unwrap_or_default(), fixes });
        }
        if let Some(asked) = self.unasked_encoding(tab, cx) {
            // EditorConfigBundle: `inspection.file.encoding.mismatch.descriptor`, `….apply`, `….ignore`.
            let text = format!("Current file encoding doesn't match {} from .editorconfig", asked.name()).into();
            let fixes: Vec<(SharedString, Fix)> = vec![
                ("Apply .editorconfig encoding".into(), Self::apply_asked_encoding),
                ("Ignore".into(), |area, path, _, cx| {
                    encodings::set_asked(&area.root, path, None);
                    cx.notify();
                }),
            ];
            problems.push(EncodingProblem { severity: Severity::Warning, text, fixes });
        }
        problems
    }

    /// `ChangeEncodingFix`.
    fn choose_other_encoding(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.cached_editor(path).map(|editor| PopupPlace::at_caret(editor.read(cx), cx)) {
            self.show_encodings(path, EncodingsPlace::Fix(place), window, cx);
        }
    }

    /// `ReloadInAnotherEncodingFix`: only while nothing is unsaved.
    fn reload_in_other_encoding(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        if !self.entry(path).is_some_and(EditorTab::dirty) {
            self.choose_other_encoding(path, window, cx);
        }
    }

    /// The banners of these problems over the editor of the group `side` (`FileLevelIntentionComponent`).
    pub(super) fn encoding_banners(&self, tab: &EditorTab, side: usize, cx: &Context<Self>) -> Vec<EditorNotificationPanel> {
        let banner = |(index, problem): (usize, EncodingProblem)| {
            let status = if problem.severity == Severity::Error { Status::Error } else { Status::Warning };
            let banner = EditorNotificationPanel::new(format!("encoding-banner-{side}-{index}"), status, problem.text).unported_gear();
            problem.fixes.into_iter().fold(banner, |banner, (text, run)| {
                let (area, path) = (cx.weak_entity(), tab.path.clone());
                banner.link(text, move |_, window, cx| _ = area.update(cx, |area, cx| run(area, &path, window, cx)))
            })
        };
        self.problems_of(tab, cx).into_iter().enumerate().map(banner).collect()
    }

    /// `ApplyEditorConfigEncodingQuickFix`. IntelliJ writes the text even if it loses characters; this asks before.
    fn apply_asked_encoding(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        self.with_encoding_subject(path, window, cx, |this, subject, window, cx| {
            if let Some(subject) = subject {
                this.apply_asked_encoding_to(subject, window, cx);
            }
        });
    }

    fn apply_asked_encoding_to(&mut self, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let Some((asked, _)) = subject.text.wanted_encoding() else { return };
        let (area, handle, path) = (cx.weak_entity(), window.window_handle(), subject.path.clone());
        let apply = move |cx: &mut App| {
            let apply = |window: &mut Window, cx: &mut App| {
                area.update(cx, |area, cx| {
                    encodings::set_asked(&area.root, &path, Some(asked));
                    area.change_formats(vec![path], move |format| format.with_charset(asked), window, cx, |_, _, _, _| {});
                })
                .ok();
            };
            handle.update(cx, |_, window, cx| apply(window, cx)).ok();
        };
        if subject.converting(asked) == Safety::NoWay {
            ask_to_convert(
                &subject,
                asked,
                window,
                Box::new(move |agreed, cx| {
                    if agreed {
                        cx.defer(apply)
                    }
                }),
                cx,
            );
        } else {
            cx.defer(apply);
        }
    }

    /// Gives the project, or with none in `charset` all projects, another encoding, in which the open files that have none of their
    /// own are read again (`EncodingProjectManagerImpl.setEncoding` without a file).
    pub(crate) fn set_project_encoding(&mut self, charset: Option<Charset>, window: &mut Window, cx: &mut Context<Self>) {
        encodings::change(&self.root, |encodings| encodings.project = charset);
        self.read_again_in_their_encodings(window, cx);
    }

    /// What was chosen on the settings page: asks how to change each file that has another encoding now, one after the other
    /// (`setMapping`), and takes the rest. A file that isn't to be changed loses the encoding it had, as in IntelliJ.
    pub(crate) fn apply_encodings(&mut self, chosen: Encodings, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all_then(super::SaveReason::Asked, window, cx, |this, _, window, cx| this.apply_encodings_to_saved(chosen, window, cx));
    }

    fn apply_encodings_to_saved(&mut self, mut chosen: Encodings, window: &mut Window, cx: &mut Context<Self>) {
        let before = encodings::of_project(&self.root).files;
        let is_content = |path: &MachinePath| path.starts_with(&self.root) && !self.is_excluded(path);
        let files: BTreeMap<_, _> =
            chosen.files.iter().filter(|(path, _)| is_content(path)).map(|(path, charset)| (path.clone(), *charset)).collect();
        let is_asked =
            |(path, charset): &(MachinePathBuf, Charset)| !crate::files::is_folder(path, cx) && before.get(path) != Some(charset);
        let asked = files.clone().into_iter().filter(is_asked).collect();
        chosen.files = files;
        self.ask_for_encodings(asked, chosen, window, cx);
    }

    fn ask_for_encodings(
        &mut self,
        mut asked: VecDeque<(MachinePathBuf, Charset)>,
        mut chosen: Encodings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, charset)) = asked.pop_front() {
            return self.with_encoding_subject(&path.clone(), window, cx, move |this, subject, window, cx| {
                let Some(subject) = subject else {
                    chosen.files.remove(&path);
                    return this.ask_for_encodings(asked, chosen, window, cx);
                };
                let over = jolt_settings::dialog_window(cx).unwrap_or_else(|| window.window_handle());
                let done = move |this: &mut Self, is_agreed: bool, window: &mut Window, cx: &mut Context<Self>| {
                    if !is_agreed {
                        chosen.files.remove(&path);
                    }
                    this.ask_for_encodings(asked, chosen, window, cx);
                };
                this.choose_encoding(&Rc::new(subject), charset, over, done, window, cx);
            });
        }
        encodings::change(&self.root, |encodings| encodings.choose(chosen));
        self.read_again_in_their_encodings(window, cx);
        cx.set_global(encodings::EncodingsApplied);
    }

    /// `reloadAllFilesUnder`: reads the open files again whose encoding isn't what is chosen for them any more, everything saved.
    pub(crate) fn read_again_in_their_encodings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all_then(super::SaveReason::Asked, window, cx, |this, _, window, cx| this.read_in_their_encodings(window, cx));
    }

    fn read_in_their_encodings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in self.document_paths() {
            let is_same = |state: &storage::FileState| {
                let read = jolt_editor::document::decode(&state.bytes(), &path);
                read.is_none_or(|read| read.format == state.original)
            };
            let Some(tab) = self.entry(&path).filter(|tab| !tab.dirty()) else { continue };
            if tab.file.as_ref().is_some_and(|state| !is_same(state)) {
                self.reload_line_status_base(&path, cx);
                self.replace(&path, window, cx);
            }
        }
        cx.notify();
    }
}

/// The delay after a change before the text is looked at again (`DaemonCodeAnalyzerSettings.AUTOREPARSE_DELAY`).
const CHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(300);
/// How many problems there are at most in a text (`checkIfCharactersWillBeLostAfterSave`).
const MOST_PROBLEMS: usize = 200;

fn inspection_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.InspectionsBundle", key, args, cx).unwrap_or_default()
}

/// The characters of the text that the encoding lacks, those beside each other together.
fn lacking(text: &Document, charset: Charset) -> Vec<std::ops::Range<usize>> {
    let rope = text.rope();
    let bytes = charset.unmappable(&text.contents());
    bytes.into_iter().take(MOST_PROBLEMS).map(|range| rope.byte_to_char(range.start)..rope.byte_to_char(range.end)).collect()
}

/// `IncompatibleEncodingDialog`: whether to read the file again or to write it, which `safety` says how good an idea each is; asks
/// once more about a bad one, over the window `frame`. `then` hears of the answer, none if it was cancelled.
fn ask_how(
    subject: Rc<Subject>,
    charset: Charset,
    [reloading, converting]: [Safety; 2],
    then: impl FnOnce(Option<Changing>, &mut App) + 'static,
    frame: AnyWindowHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let name = subject.name();
    let title = message("reload.or.convert.dialog.title", &[&name, charset.name()], cx);
    let text = message("dialog.message.incompatible.encoding", &[charset.name(), &name], cx);
    let (content, content_size) = crate::dialogs::icon_message(AlertIcon::Question, &text, window, cx);
    let (reload, convert) = (message("button.reload", &[], cx), message("button.convert", &[], cx));
    let actions = [(&*reload, 0), (&*convert, 0), ("Cancel", CANCEL_ORDER)];
    let order = south_order(&actions);
    let button = |&(text, index): &(&str, usize)| match index {
        2 => DialogButton::default(text.to_owned()),
        _ => DialogButton::new(text.to_owned()),
    };
    let buttons = order.iter().map(button).collect();
    let order: Rc<Vec<usize>> = Rc::new(order.iter().map(|(_, index)| *index).collect());
    let changing = move |result: DialogResult| match result {
        DialogResult::Button(button) => match order.get(button) {
            Some(0) => Some(Changing::Reload),
            Some(1) => Some(Changing::Convert),
            _ => None,
        },
        _ => None,
    };
    let (chosen, agreed) = (changing.clone(), Rc::new(Cell::new(false)));
    let before_close: Rc<jolt_ui::dialog::CloseCheck> = Rc::new(move |result, window, cx| {
        let asks = match chosen(result) {
            Some(Changing::Reload) => reloading == Safety::NoWay,
            Some(Changing::Convert) => converting == Safety::NoWay,
            _ => false,
        };
        if !asks || agreed.get() {
            return true;
        }
        let (agreed, dialog) = (agreed.clone(), window.window_handle());
        let answered = move |is_agreed: bool, cx: &mut App| {
            agreed.set(is_agreed);
            let result = if is_agreed { result } else { DialogResult::Cancel };
            cx.defer(move |cx| _ = dialog.update(cx, |_, window, cx| DialogWrapper::close_window(result, window, cx)));
        };
        let ask = if chosen(result) == Some(Changing::Reload) { ask_to_reload } else { ask_to_convert };
        frame.update(cx, |_, window, cx| ask(&subject, charset, window, Box::new(answered), cx)).ok();
        false
    });
    let options = DialogOptions { buttons, before_close: Some(before_close), ..DialogOptions::new(title, content, content_size) };
    DialogWrapper::open(options, window, move |result, cx| then(changing(result), cx), cx);
}

/// What the status bar's widget shows (`EncodingPanel.getWidgetState`).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct EncodingState {
    pub text: SharedString,
    pub tooltip: SharedString,
    /// Whether it can be another one.
    pub is_enabled: bool,
}

impl EncodingState {
    /// `getCharsetAndTheReasonTooltip`.
    pub(super) fn of(tab: &EditorTab, content: &super::TabContent, cx: &App) -> Self {
        let state = tab.file.as_ref();
        let declared = match (state, content) {
            (Some(state), super::TabContent::Editor(editor)) => state.declared(editor.read(cx).document()),
            _ => None,
        };
        let of_file = state.map(|state| state.format.charset).unwrap_or_default();
        let to_convert = refuses_to_convert(&tab.path, declared);
        let to_reload = refuses_to_reload(&tab.path, declared, state.and_then(|state| state.detected));
        let refusals = to_convert.zip(to_reload);
        let charset = declared.filter(|_| refusals.is_some_and(|(_, to_reload)| to_reload == Refusal::ByFile)).unwrap_or(of_file);
        let of_revision = tab.revision.as_ref().and_then(|revision| revision.encoding());
        let text = of_revision.unwrap_or(charset.name());
        let mut tooltip = message("status.bar.text.file.encoding", &[text], cx).to_string();
        if let Some((to_convert, to_reload)) = refusals {
            let mut reasons = to_convert.text(cx).to_string();
            if to_convert != to_reload {
                reasons = format!("{reasons}, {}", to_reload.text(cx));
            }
            tooltip = format!("{tooltip} ({reasons})");
        }
        Self { text: text.into(), tooltip: tooltip.into(), is_enabled: refusals.is_none() }
    }
}

/// Hears whether to go on.
type Answered = Box<dyn FnOnce(bool, &mut App)>;

/// The question of Reload when the file isn't in that encoding, or why it can't be read in it.
fn ask_to_reload(subject: &Subject, charset: Charset, window: &mut Window, answered: Answered, cx: &mut App) {
    let refusal = subject.refuses_to_reload();
    let why = refusal.map(|refusal| format!("Why: {}<br>", refusal.text(cx))).unwrap_or_default();
    let current = subject.declared.filter(|_| refusal == Some(Refusal::ByFile)).unwrap_or(subject.format.charset);
    let explanation = format!("<br><br>{why}Current encoding: '{}'", current.name());
    let is_marked = subject.format.bom;
    let key = if is_marked { "dialog.title.file.0.can.t.be.reloaded" } else { "dialog.title.file.0.most.likely.isn.t.stored" };
    let text = message(key, &[&subject.name(), charset.name(), &explanation], cx);
    let anyway = message("button.reload.anyway", &[], cx);
    ask(text, charset, (!is_marked).then_some(anyway), window, answered, cx);
}

/// The question of Convert when the encoding lacks characters of the text, or the text says that it is in another.
fn ask_to_convert(subject: &Subject, charset: Charset, window: &mut Window, answered: Answered, cx: &mut App) {
    let why = match subject.refuses_to_convert() {
        Some(refusal) => refusal.text(cx),
        None => message("encoding.unsupported.characters.message", &[charset.name()], cx),
    };
    let text = format!("{}<br><br>{why}", message("encoding.do.not.convert.message", &[charset.name()], cx));
    let anyway = message("button.convert.anyway", &[], cx);
    ask(text.into(), charset, Some(anyway), window, answered, cx);
}

/// A warning with a button to go on `anyway`, or an error without one.
fn ask(
    text: SharedString,
    charset: Charset,
    anyway: Option<SharedString>,
    window: &Window,
    answered: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    let has_choice = anyway.is_some();
    let options = AlertOptions {
        title: message("incompatible.encoding.dialog.title", &[charset.name()], cx),
        message: format!("<html>{text}").into(),
        // `Messages.showDialog` with Cancel as the default.
        default: usize::from(has_choice),
        icon: if has_choice { AlertIcon::Warning } else { AlertIcon::Error },
        options: anyway.map_or_else(|| vec!["OK".into()], |anyway| vec![anyway, "Cancel".into()]),
        do_not_ask: None,
        help: None,
    };
    AlertDialog::show(options, window, move |choice, cx| answered(has_choice && choice == Some(0), cx), cx);
}
