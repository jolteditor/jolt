// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ReformatCodeAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/ReformatFilesDialog.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/LayoutProjectCodeDialog.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/LayoutDirectoryDialog.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/OptimizeImportsAction.java

//! Reformat Code and Optimize Imports for files and folders without an editor, as from the Project view, and what they ask
//! before. IntelliJ's Rearrange entries isn't there, which language servers don't have.

use gpui::{App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px};
use jolt_protocol::{ListSearchedFiles, SearchedFiles};
use jolt_settings::AppProperties;
use jolt_ui::button::{self, Button};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item, Layout, Rectangle};
use jolt_ui::gui_form::{GridForm, bounds, check_box_item, label, label_item, label_size, nested_bounds, place, place_combo};
use jolt_ui::text_field::TextField;
use jolt_ui::titled_separator::TitledSeparator;
use jolt_ui::{Insets, Size};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::bulk::{Run, Target, run};
use super::dialog::with_tooltip;
use super::{CODE_CLEANUP_KEY, CODE_INSIGHT, LastRun, OPTIMIZE_IMPORTS_KEY, PROCESS_CHANGED_TEXT_KEY, Step};
use crate::find_files::{SCOPE_COMBO_WIDTH, SCOPE_MIN_WIDTH, recent_masks, scope_of};
use crate::language_servers::LanguageServers;
use crate::main_menu::{control_text, message};
use crate::read_only_status::ReadonlyStatusHandler;
use crate::workbench::Workbench;
use crate::workers;

/// `UIUtil.LARGE_VGAP`.
const LARGE_VGAP: i32 = 12;

fn text(key: &str, cx: &App) -> String {
    message(CODE_INSIGHT, key, &[], cx)
}

fn box_text(key: &str, cx: &App) -> String {
    control_text(CODE_INSIGHT, key, &[], cx).to_string()
}

/// `GridLayoutManager(rows, columns, new Insets(0, 0, 0, 0), -1, -1)`.
fn grid(rows: usize, columns: usize) -> GridLayoutManager {
    GridLayoutManager::with_margin_and_gaps(rows, columns, Insets::all(0), -1, -1)
}

/// The constraints of the forms' panels.
fn panel_constraints(row: usize, columns: usize) -> C {
    let both = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
    C::new(row, 0, 1, columns, C::ANCHOR_CENTER, C::FILL_BOTH, both, both)
}

fn vertical_spacer(row: usize) -> Item {
    Item::spacer(C::new(row, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_VERTICAL, 1, C::SIZEPOLICY_WANT_GROW))
}

fn horizontal_spacer(row: usize, column: usize) -> Item {
    Item::spacer(C::new(row, column, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, 1))
}

/// Whether an action can be done to files or folders, so many of them folders, without an editor (`isActionAvailable`).
pub(crate) fn is_available(step: Step, paths: &[MachinePathBuf], folders: usize, servers: &LanguageServers, cx: &App) -> bool {
    match folders {
        0 => paths.iter().any(|path| servers.may_change(path, |client| step.can(client), cx)),
        // It isn't known what is in it.
        1 => paths.len() == 1 && jolt_settings::trusted_projects::is_trusted(servers.root()),
        _ => false,
    }
}

/// `ReformatCodeAction.actionPerformed` and `OptimizeImportsAction.actionPerformedImpl` without an editor.
pub(crate) fn start(step: Step, paths: &[MachinePathBuf], workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
    let Some(target) = Target::of(paths, cx) else { return };
    match target {
        Target::Files(_) if step == Step::OptimizeImports => run(Run::of(step, target), workbench, window, cx),
        Target::Files(files) => {
            let ask = {
                let files = files.clone();
                move |_: &mut Workbench, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Workbench>| {
                    if answer.is_ok() {
                        ask_about_files(files, window, cx);
                    }
                }
            };
            ReadonlyStatusHandler::of(&workbench.editors, cx).ensure_writable(files, workbench, ask, window, cx);
        }
        Target::Folder(folder) => {
            let looked = {
                let folder = folder.clone();
                let reader = crate::project_files::Reader::new(workbench.root(), cx);
                let changed = changed_files(workbench.root(), &folder, cx);
                cx.background_spawn(async move {
                    let has_subfolders = reader.read(&folder).await.iter().any(|entry| entry.is_folder && !entry.is_link);
                    (!changed.await.is_empty(), has_subfolders)
                })
            };
            cx.spawn_in(window, async move |this, cx| {
                let (has_changes, has_subfolders) = looked.await;
                let ask = |this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| match step {
                    Step::OptimizeImports => ask_about_imports(folder, has_changes, this, window, cx),
                    _ => ask_about_folder(folder, has_changes, has_subfolders, this, window, cx),
                };
                this.update_in(cx, ask).ok();
            })
            .detach();
        }
    }
}

/// Opens a dialog with the text and the buttons Cancel and `accept`, and runs what it was told.
fn open(
    options: DialogOptions,
    accept: String,
    chosen: impl FnOnce(&mut App) -> Run + 'static,
    window: &Window,
    cx: &mut Context<Workbench>,
) {
    let options = DialogOptions { buttons: vec![DialogButton::new("Cancel"), DialogButton::default(accept)], ..options };
    let (this, handle) = (cx.weak_entity(), window.window_handle());
    let closed = move |result: DialogResult, cx: &mut App| {
        if result != DialogResult::Button(1) {
            return;
        }
        let chosen = chosen(cx);
        handle.update(cx, |_, window, cx| this.update(cx, |this, cx| run(chosen, this, window, cx)).ok()).ok();
    };
    DialogWrapper::open(options, window, closed, cx);
}

/// A check box of these dialogs, which `set` tells of its new state; disabled without a state.
fn check_box<T: 'static>(
    id: &'static str,
    text: String,
    on: Option<bool>,
    set: impl Fn(&mut T, bool, &mut Window, &mut Context<T>) + 'static,
    cx: &Context<T>,
) -> CheckBox {
    let toggle = cx.listener(move |this, on: &bool, window, cx| {
        set(this, *on, window, cx);
        cx.notify();
    });
    let check_box = CheckBox::new(id, text, on.unwrap_or_default()).enabled(on.is_some());
    check_box.on_toggle(move |on, window, cx| toggle(&on, window, cx))
}

/// `ReformatFilesDialog`: what else to do to the selected files.
struct FilesDialog {
    /// None where no server can.
    optimizes_imports: Option<bool>,
    /// None without changes.
    only_changes: Option<bool>,
    cleans_up: Option<bool>,
}

impl FilesDialog {
    fn texts(cx: &App) -> [String; 4] {
        ["dialog.reformat.files.reformat.selected.files.label", "dialog.reformat.files.optimize.imports.checkbox"]
            .into_iter()
            .chain(["reformat.option.vcs.changed.region", "reformat.option.code.cleanup"])
            .map(|key| box_text(key, cx))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or_default()
    }

    fn form(window: &Window, cx: &App) -> GridForm {
        let [question, checks @ ..] = Self::texts(cx);
        let mut items = vec![label_item(0, C::ANCHOR_WEST, &question, window, cx)];
        items.extend(checks.iter().enumerate().map(|(index, text)| check_box_item(index + 1, text, window, cx)));
        items.push(vertical_spacer(checks.len() + 1));
        let panel = GridPanel { layout: grid(items.len(), 1), insets: Insets::all(0), items };
        GridForm::new(1, 2, vec![Item::grid(panel_constraints(0, 1), panel), horizontal_spacer(0, 1)]).with_margin(Insets {
            top: 0,
            left: 4,
            bottom: 0,
            right: 0,
        })
    }

    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = Self::form(window, cx).layout(area);
        let at = |row: usize| nested_bounds(&layout, 0, row);
        let [question, imports, changes, clean_up] = Self::texts(cx);
        let clean_up = check_box("reformat-clean-up", clean_up, self.cleans_up, |this: &mut Self, on, _, _| this.cleans_up = Some(on), cx);
        let why = self.cleans_up.is_none().then(|| "The files' language servers can't clean up code".to_owned());
        div()
            .relative()
            .size_full()
            .children(label(question, at(0), cx))
            .children(place(
                at(1),
                check_box("reformat-imports", imports, self.optimizes_imports, |this, on, _, _| this.optimizes_imports = Some(on), cx),
            ))
            .children(place(
                at(2),
                check_box("reformat-changes", changes, self.only_changes, |this, on, _, _| this.only_changes = Some(on), cx),
            ))
            .children(place(at(3), with_tooltip("reformat-clean-up", why, clean_up)))
    }

    /// `doOKAction`.
    fn save(&self) {
        for (key, on) in [
            (OPTIMIZE_IMPORTS_KEY, self.optimizes_imports),
            (CODE_CLEANUP_KEY, self.cleans_up),
            (PROCESS_CHANGED_TEXT_KEY, self.only_changes),
        ] {
            if let Some(on) = on {
                AppProperties::set(key, on.into());
            }
        }
    }
}

impl Render for FilesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

/// The files in a folder that changed since the last commit.
fn changed_files(project: &MachinePath, folder: &MachinePath, cx: &mut App) -> impl Future<Output = Vec<MachinePathBuf>> + use<> {
    let request = ListSearchedFiles { scope: scope_of(folder, project, SearchedFiles::Changed) };
    let files = workers::ask(project, |_| request, cx);
    let machine = project.machine();
    async move { files.await.into_iter().flatten().map(|path| machine.path(&path)).collect() }
}

fn ask_about_files(files: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Workbench>) {
    cx.spawn_in(window, async move |this, cx| {
        let changed = this.update(cx, |this, cx| {
            let project = this.language_servers.read(cx).root().to_path_buf();
            changed_files(&project, &project, cx)
        });
        let Ok(changed) = changed else { return };
        let changed = changed.await;
        let has_changes = files.iter().any(|file| changed.contains(file));
        let ask = |this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            let servers = this.language_servers.read(cx);
            let can = |step: Step| files.iter().any(|path| servers.may_change(path, |client| step.can(client), cx));
            let (last, imports, clean_up) = (LastRun::load(), can(Step::OptimizeImports), can(Step::CleanUp));
            let content = cx.new(|_| FilesDialog {
                optimizes_imports: imports.then_some(last.optimizes_imports),
                only_changes: has_changes.then_some(last.only_changes),
                cleans_up: clean_up.then_some(last.cleans_up),
            });
            let form = FilesDialog::form(window, cx);
            let options = DialogOptions {
                content_min_size: Some(form.minimum_size()),
                ..DialogOptions::new(text("dialog.reformat.files.title", cx), content.clone(), form.preferred_size())
            };
            let chosen = move |cx: &mut App| {
                let dialog = content.read(cx);
                dialog.save();
                Run {
                    optimizes_imports: dialog.optimizes_imports.unwrap_or_default(),
                    cleans_up: dialog.cleans_up.unwrap_or_default(),
                    only_changes: dialog.only_changes.unwrap_or_default(),
                    ..Run::of(Step::Reformat, Target::Files(files))
                }
            };
            open(options, "OK".into(), chosen, window, cx);
        };
        this.update_in(cx, ask).ok();
    })
    .detach();
}

/// The Reformat Code dialog's items (`$$$setupUI$$$`), and those of its panels.
const HEADING: usize = 1;
const OPTIONS: usize = 2;
const FILTERS: usize = 4;
const SCOPE_ROW: usize = 0;
const MASK_ROW: usize = 1;

/// `LayoutDirectoryDialog`, and `LayoutProjectCodeDialog` for the whole project: what of a folder to reformat, and what else
/// to do to it.
struct FolderDialog {
    heading: String,
    /// None for the project.
    subfolders: Option<Subfolders>,
    optimizes_imports: bool,
    /// None without changes.
    only_changes: Option<bool>,
    cleans_up: bool,
    has_scope: bool,
    scope: Entity<ComboBox>,
    has_mask: bool,
    mask: Entity<ComboBox>,
}

#[derive(Clone, Copy)]
struct Subfolders {
    exist: bool,
    are_included: bool,
}

/// A bounds' place in the form.
fn within(origin: Option<Rectangle>, bounds: Option<Rectangle>) -> Option<Rectangle> {
    let (origin, bounds) = (origin?, bounds?);
    Some(Rectangle { x: origin.x + bounds.x, y: origin.y + bounds.y, ..bounds })
}

impl FolderDialog {
    /// The options, from the top.
    fn options(cx: &App) -> [String; 4] {
        [
            box_text("checkbox.reformat.project.include.subdirectories", cx),
            box_text("checkbox.optimize.imports", cx),
            box_text("radio.button.reformat.only.vcs.changed.text", cx),
            box_text("checkbox.reformat.project.cleanup.code", cx),
        ]
    }

    /// Those of the filters.
    fn filters(cx: &App) -> [String; 2] {
        [box_text("checkbox.reformat.project.scope", cx), box_text("checkbox.reformat.project.file.masks", cx)]
    }

    fn form(&self, window: &Window, cx: &App) -> GridForm {
        // `IdeBorderFactory.createTitledBorder`.
        let (top, left, bottom) = TitledSeparator::border_insets(cx);
        let insets = Insets { top: top as i32, left: left as i32, bottom: bottom as i32, right: 0 };
        let mut options: Vec<_> = Self::options(cx).iter().enumerate().map(|(row, text)| check_box_item(row, text, window, cx)).collect();
        options[0].visible = self.subfolders.is_some();
        options.push(vertical_spacer(options.len()));
        let options = GridPanel { layout: grid(options.len(), 1), insets, items: options };
        let options = GridPanel {
            layout: grid(1, 2),
            insets: Insets::all(0),
            items: vec![Item::grid(panel_constraints(0, 1), options), horizontal_spacer(0, 1)],
        };
        let (both, combo_height) = (C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW, combo_box::height(cx) as i32);
        let [scope_text, mask_text] = Self::filters(cx);
        let row = |row: usize, items: Vec<Item>| {
            Item::grid(panel_constraints(row, 2), GridPanel { layout: grid(1, 3), insets: Insets::all(0), items })
        };
        let scope = |width: f32| Size::new((width + button::height(cx)) as i32, combo_height);
        let scope_row = vec![
            check_box_item(0, &scope_text, window, cx),
            Item::new(C::new(0, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_NONE, both, both), scope(SCOPE_MIN_WIDTH), scope(SCOPE_COMBO_WIDTH)),
            horizontal_spacer(0, 2),
        ];
        let mask = Size::new(self.mask.read(cx).preferred_width(window, cx) as i32, combo_height);
        let mut mask_box = check_box_item(0, &mask_text, window, cx);
        mask_box.constraints.h_size_policy = C::SIZEPOLICY_FIXED;
        let mask_row = vec![
            mask_box,
            Item::new(C::new(0, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_NONE, C::SIZEPOLICY_CAN_GROW, C::SIZEPOLICY_FIXED), mask, mask),
            horizontal_spacer(0, 2),
        ];
        // The warning in its third row never shows: any text is a mask (`PatternUtil.convertToRegex` escapes it).
        let filters =
            GridPanel { layout: grid(4, 2), insets, items: vec![row(SCOPE_ROW, scope_row), row(MASK_ROW, mask_row), vertical_spacer(3)] };
        let nothing = Size::new(0, 0);
        GridForm::new(
            5,
            4,
            vec![
                Item::new(panel_constraints(0, 3), nothing, nothing),
                Item::new(
                    C::new(HEADING, 0, 1, 3, C::ANCHOR_WEST, C::FILL_NONE, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED),
                    label_size(&self.heading, window, cx),
                    label_size(&self.heading, window, cx),
                ),
                Item::grid(panel_constraints(2, 3), options),
                horizontal_spacer(2, 3),
                Item::grid(panel_constraints(3, 3), filters),
                Item::new(panel_constraints(4, 4).with_minimum_size(Size::new(-1, 5)), nothing, nothing),
            ],
        )
    }

    fn option(&self, row: usize, text: String, cx: &Context<Self>) -> CheckBox {
        match row {
            0 => {
                let subfolders = self.subfolders.unwrap_or(Subfolders { exist: false, are_included: false });
                let set = |this: &mut Self, are_included, _: &mut Window, _: &mut Context<Self>| {
                    this.subfolders = Some(Subfolders { exist: true, are_included });
                };
                check_box("reformat-subfolders", text, subfolders.exist.then_some(subfolders.are_included), set, cx)
            }
            1 => check_box("reformat-imports", text, Some(self.optimizes_imports), |this, on, _, _| this.optimizes_imports = on, cx),
            2 => check_box("reformat-changes", text, self.only_changes, |this, on, _, _| this.only_changes = Some(on), cx),
            _ => check_box("reformat-clean-up", text, Some(self.cleans_up), |this, on, _, _| this.cleans_up = on, cx),
        }
    }

    fn render_filters(&self, layout: &Layout, cx: &mut Context<Self>) -> Div {
        let at = |row: usize, column: usize| {
            let inner = layout.nested.get(FILTERS).and_then(|filters| bounds(filters.as_ref()?.nested.get(row)?.as_ref()?, column));
            within(nested_bounds(layout, FILTERS, row), inner)
        };
        let [scope_text, mask_text] = Self::filters(cx);
        let set_scope = |this: &mut Self, on: bool, _: &mut Window, cx: &mut Context<Self>| {
            this.has_scope = on;
            this.scope.update(cx, |scope, cx| scope.set_enabled(on, cx));
        };
        // `FindInProjectUtil.initFileFilter`.
        let set_mask = |this: &mut Self, on: bool, window: &mut Window, cx: &mut Context<Self>| {
            this.has_mask = on;
            this.mask.update(cx, |mask, cx| mask.set_enabled(on, cx));
            if let Some(field) = this.mask.read(cx).editor().filter(|_| on).cloned() {
                field.update(cx, |field, cx| field.select_all(cx));
                TextField::focus(&field, window, cx);
            }
        };
        let scope_check = check_box("reformat-scope", scope_text, Some(self.has_scope), set_scope, cx);
        let mask_check = check_box("reformat-mask", mask_text, Some(self.has_mask), set_mask, cx);
        let (chooser, button) = (at(SCOPE_ROW, 1), button::height(cx));
        let scope = chooser.map(|chooser| {
            let width = chooser.width as f32 - button;
            self.scope.update(cx, |scope, _| scope.lay_out(width));
            // The browse button edits the scopes (`EditScopesDialog`), which Jolt does not have yet.
            let browse = Button::browse("reformat-scopes").enabled(false).unported();
            div().flex().child(div().w(px(width)).child(self.scope.clone())).child(browse)
        });
        div()
            .children(place(at(SCOPE_ROW, 0), scope_check))
            .children(scope.and_then(|scope| place(chooser, scope)))
            .children(place(at(MASK_ROW, 0), mask_check))
            .children(place_combo(at(MASK_ROW, 1), &self.mask, cx))
    }

    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = self.form(window, cx).layout(area);
        let title = |bounds: Option<Rectangle>, key: &str| {
            let width = bounds.map_or(0., |bounds| bounds.width as f32);
            place(bounds, TitledSeparator::new(text(key, cx)).render_border(width, window, cx))
        };
        let options = nested_bounds(&layout, OPTIONS, 0);
        let titles =
            [title(options, "reformat.directory.dialog.options"), title(bounds(&layout, FILTERS), "reformat.directory.dialog.filters")];
        let rows = layout.nested.get(OPTIONS).and_then(|panel| panel.as_ref()?.nested.first()?.as_ref());
        let checks: Vec<_> = Self::options(cx)
            .into_iter()
            .enumerate()
            .filter_map(|(row, text)| place(within(options, rows.and_then(|rows| bounds(rows, row))), self.option(row, text, cx)))
            .collect();
        div()
            .relative()
            .size_full()
            .children(label(self.heading.clone(), bounds(&layout, HEADING), cx))
            .children(titles.into_iter().flatten())
            .children(checks)
            .child(self.render_filters(&layout, cx))
    }

    /// `doOKAction`. The cleanup isn't kept.
    fn save(&self) {
        AppProperties::set(OPTIMIZE_IMPORTS_KEY, self.optimizes_imports.into());
        if let Some(on) = self.only_changes {
            AppProperties::set(PROCESS_CHANGED_TEXT_KEY, on.into());
        }
    }
}

impl Render for FolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

fn ask_about_folder(
    folder: MachinePathBuf,
    has_changes: bool,
    has_subfolders: bool,
    workbench: &mut Workbench,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    let is_project = workbench.language_servers.read(cx).root() == folder;
    let path = folder.to_string_lossy();
    let (source, ..) = workbench.editors.read(cx).search_everywhere(cx);
    let (last, key) = (LastRun::load(), if is_project { "process.scope.project" } else { "process.scope.directory" });
    let content = cx.new(|cx| {
        let scope = source.scope_chooser(cx);
        let mask = cx.new(|cx| {
            let masks: Vec<gpui::SharedString> = recent_masks(cx).into_iter().map(Into::into).collect();
            let first = masks.first().cloned().unwrap_or_default();
            ComboBox::editable(masks, &first, cx)
        });
        for combo in [&scope, &mask] {
            combo.update(cx, |combo, cx| combo.set_enabled(false, cx));
        }
        FolderDialog {
            heading: message(CODE_INSIGHT, key, &[&path], cx),
            subfolders: (!is_project).then_some(Subfolders { exist: has_subfolders, are_included: has_subfolders }),
            optimizes_imports: last.optimizes_imports,
            only_changes: has_changes.then_some(last.only_changes),
            cleans_up: last.cleans_up,
            has_scope: false,
            scope,
            has_mask: false,
            mask,
        }
    });
    let form = content.read(cx).form(window, cx);
    let options = DialogOptions {
        content_min_size: Some(form.minimum_size()),
        help: Some("Reformat Code on Directory Dialog"),
        ..DialogOptions::new(message("messages.CodeStyleBundle", "process.reformat.code", &[], cx), content.clone(), form.preferred_size())
    };
    let chosen = move |cx: &mut App| {
        let dialog = content.read(cx);
        dialog.save();
        Run {
            optimizes_imports: dialog.optimizes_imports,
            cleans_up: dialog.cleans_up,
            with_subfolders: dialog.subfolders.is_none_or(|subfolders| subfolders.are_included),
            only_changes: dialog.only_changes.unwrap_or_default(),
            mask: dialog.has_mask.then(|| dialog.mask.read(cx).selected_text(cx).to_string()),
            scope: dialog.has_scope.then(|| source.searched(dialog.scope.read(cx).selected())),
            ..Run::of(Step::Reformat, Target::Folder(folder))
        }
    };
    open(options, text("reformat.code.accept.button.text", cx), chosen, window, cx);
}

/// `OptimizeImportsDialog`, whose content is a `FormBuilder`'s.
struct ImportsDialog {
    heading: String,
    /// None without changes.
    only_changes: Option<bool>,
}

impl ImportsDialog {
    fn form(&self, window: &Window, cx: &App) -> GridForm {
        let items = vec![
            label_item(0, C::ANCHOR_WEST, &self.heading, window, cx),
            check_box_item(1, &box_text("process.scope.changed.files", cx), window, cx),
        ];
        // `GridBagLayout`, whose rows have no other gap than their insets.
        let layout = GridLayoutManager::with_margin_and_gaps(2, 1, Insets::all(0), 0, LARGE_VGAP);
        GridForm::new(1, 1, vec![Item::grid(panel_constraints(0, 1), GridPanel { layout, insets: Insets::all(0), items })])
    }

    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = self.form(window, cx).layout(area);
        let changes = box_text("process.scope.changed.files", cx);
        let changes =
            check_box("optimize-changed", changes, self.only_changes, |this: &mut Self, on, _, _| this.only_changes = Some(on), cx);
        div()
            .relative()
            .size_full()
            .children(label(self.heading.clone(), nested_bounds(&layout, 0, 0), cx))
            .children(place(nested_bounds(&layout, 0, 1), changes))
    }
}

impl Render for ImportsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

fn ask_about_imports(folder: MachinePathBuf, has_changes: bool, workbench: &Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
    let is_project = workbench.language_servers.read(cx).root() == folder;
    let heading = match folder.file_name().filter(|_| !is_project) {
        Some(name) => message(CODE_INSIGHT, "process.scope.directory", &[&name.to_string_lossy()], cx),
        None => message(CODE_INSIGHT, "process.scope.project", &[&folder.to_string_lossy()], cx),
    };
    let content = cx.new(|_| ImportsDialog { heading, only_changes: has_changes.then_some(LastRun::load().only_changes) });
    let form = content.read(cx).form(window, cx);
    let options = DialogOptions {
        content_min_size: Some(form.minimum_size()),
        help: Some("editing.manageImports"),
        ..DialogOptions::new(text("process.optimize.imports", cx), content.clone(), form.preferred_size())
    };
    // It isn't kept for the next time.
    let chosen = move |cx: &mut App| Run {
        only_changes: content.read(cx).only_changes.unwrap_or_default(),
        ..Run::of(Step::OptimizeImports, Target::Folder(folder))
    };
    open(options, text("reformat.code.accept.button.text", cx), chosen, window, cx);
}
