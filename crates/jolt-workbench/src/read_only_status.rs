// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-api/src/com/intellij/openapi/vfs/ReadonlyStatusHandlerBase.java
// - platform/platform-impl/src/com/intellij/openapi/vcs/readOnlyHandler/HandleType.java
// - platform/platform-impl/src/com/intellij/openapi/vcs/readOnlyHandler/ReadOnlyStatusDialog.java
// - platform/platform-impl/src/com/intellij/openapi/vcs/readOnlyHandler/ReadonlyStatusHandlerImpl.java

//! Asking to make write-protected files writable before they change.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, WeakEntity, Window};
use jolt_editor::{Editor, WriteAccess};
use jolt_lsp::FileChange;
use jolt_settings::ProjectProperties;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, DoNotAsk};
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item};
use jolt_ui::gui_form::{GridForm, bounds, label, label_size, nested_bounds, place, place_combo};
use jolt_ui::jb_list::JbList;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::{Insets, Size};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::{EditorArea, Kinds, disk};
use crate::main_menu::control_text;
use crate::target_popup::{TargetCell, TargetPresentation};
use crate::workers;

const IDE: &str = "messages.IdeBundle";
/// `ReadonlyStatusHandlerImpl.State.SHOW_DIALOG`, kept in the project.
const SHOW_DIALOG: &str = "ReadonlyStatusHandler.SHOW_DIALOG";
/// `ReadOnlyStatusDialog.getDialogPreferredSize`, the list's.
const LIST_SIZE: (i32, i32) = (500, 400);
/// The most files that the message names (`cutOff`).
const NAMED_FILES: usize = 50;
/// The least size the form gives the radio buttons.
const RADIO_SIZE: Size = Size { width: 175, height: 22 };
/// The size the form gives the change list's label, which its own goes before.
const LABEL_SIZE: Size = Size { width: 34, height: 14 };

/// `ReadonlyStatusHandler`: makes files writable, with the user's consent.
#[derive(Clone)]
pub(crate) struct ReadonlyStatusHandler {
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    /// The open files that can't be written.
    protected: Rc<RefCell<HashSet<MachinePathBuf>>>,
    /// Whether none of the project's server can, as there is no connection to it.
    cut_off: Rc<Cell<bool>>,
}

impl ReadonlyStatusHandler {
    pub fn new(
        root: &MachinePath,
        area: WeakEntity<EditorArea>,
        protected: Rc<RefCell<HashSet<MachinePathBuf>>>,
        cut_off: Rc<Cell<bool>>,
    ) -> Self {
        Self { root: root.to_owned(), area, protected, cut_off }
    }

    fn is_cut_off(&self, path: &MachinePath) -> bool {
        self.cut_off.get() && path.machine() == self.root.machine()
    }

    pub fn of(area: &Entity<EditorArea>, cx: &App) -> Self {
        area.read(cx).read_only_handler(area.downgrade())
    }

    /// Calls `then` once each of `paths` can be written, or with the reason why one can't
    /// (`ensureFilesWritable`): at once unless there is something to ask.
    pub fn ensure_writable<T: 'static>(
        &self,
        paths: Vec<MachinePathBuf>,
        this: &mut T,
        then: impl FnOnce(&mut T, Result<(), String>, &mut Window, &mut Context<T>) + 'static,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        if paths.iter().any(|path| self.is_cut_off(path)) {
            return then(this, Err("Files are read-only while disconnected.".to_owned()), window, cx);
        }
        let (handler, kinds) = (self.clone(), Kinds::read(&self.root, paths.clone(), cx));
        workers::detach(workers::then_in(kinds, this, window, cx, move |this, kinds, window, cx| {
            let protected = kinds.protected(&paths);
            if protected.is_empty() { then(this, Ok(()), window, cx) } else { handler.ask(paths, protected, this, then, window, cx) }
        }));
    }

    fn ask<T: 'static>(
        &self,
        paths: Vec<MachinePathBuf>,
        mut protected: Vec<MachinePathBuf>,
        this: &mut T,
        then: impl FnOnce(&mut T, Result<(), String>, &mut Window, &mut Context<T>) + 'static,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        let root = self.root.clone();
        let answer = move |this: &mut T, window: &mut Window, cx: &mut Context<T>| {
            let kinds = Kinds::read(&root, paths.clone(), cx);
            workers::detach(workers::then_in(kinds, this, window, cx, move |this, kinds, window, cx| {
                let protected = kinds.protected(&paths);
                then(this, if protected.is_empty() { Ok(()) } else { Err(failed_message(&protected)) }, window, cx);
            }));
        };
        let shows = ProjectProperties::get(&self.root, SHOW_DIALOG).and_then(|shows| shows.as_bool()).unwrap_or(true);
        if !shows {
            self.make_writable(&mut protected, cx);
            return answer(this, window, cx);
        }
        let (weak, handle) = (cx.weak_entity(), window.window_handle());
        let closed = move |cx: &mut App| {
            // Once the dialog is gone and the focus is back.
            cx.defer(move |cx| {
                handle.update(cx, |_, window, cx| weak.update(cx, |this, cx| answer(this, window, cx)).ok()).ok();
            });
        };
        self.show_dialog(protected, closed, window, cx);
    }

    /// Has the editor of a file ask this one.
    pub fn give(&self, path: &MachinePath, editor: &Entity<Editor>, cx: &mut App) {
        let access = FileAccess { handler: self.clone(), path: path.to_owned() };
        editor.update(cx, |editor, _| editor.set_write_access(Some(Rc::new(access))));
    }

    /// `HandleType.USE_FILE_SYSTEM.processFiles`: leaves the files that stay as they are.
    fn make_writable(&self, paths: &mut Vec<MachinePathBuf>, cx: &mut App) {
        // The dialog closes with the answer, so this waits for it.
        let toggled = disk::toggle_read_only(&self.root, paths, cx);
        let toggled = cx.foreground_executor().block_on(toggled);
        let mut changed = Vec::new();
        for (path, toggled) in std::mem::take(paths).into_iter().zip(toggled) {
            match toggled {
                Ok(stamp) => {
                    if stamp.is_read_only {
                        paths.push(path.clone());
                    } else {
                        self.protected.borrow_mut().remove(&path);
                    }
                    changed.push((path, stamp));
                }
                Err(error) => {
                    log::info!("cannot make {} writable: {error}", path.display());
                    paths.push(path);
                }
            }
        }
        let area = self.area.clone();
        cx.defer(move |cx| _ = area.update(cx, |area, cx| area.writability_changed(&changed, cx)));
    }

    /// `ReadOnlyStatusDialog.show`, with OK's checks in `doOKAction`.
    fn show_dialog(&self, protected: Vec<MachinePathBuf>, closed: impl FnOnce(&mut App) + 'static, window: &mut Window, cx: &mut App) {
        let content = cx.new(|cx| ReadOnlyStatusDialog::new(protected.clone(), window, cx));
        let (content_size, min_size) = content.update(cx, |dialog, cx| {
            let form = dialog.form(window, cx);
            (form.preferred_size(), form.minimum_size())
        });
        let hidden = Rc::new(Cell::new(false));
        let title = ActionTexts::message(IDE, "dialog.title.clear.read.only.file.status", &[], cx).unwrap_or_default();
        let (handler, dialog, protected) = (self.clone(), content.clone(), RefCell::new(protected));
        const OK: usize = 1;
        let failed_title = title.clone();
        let options = DialogOptions {
            content_min_size: Some(min_size),
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
            do_not_ask: Some(DoNotAsk {
                text: ActionTexts::message("messages.UIBundle", "dialog.options.do.not.show", &[], cx).unwrap_or_default().into(),
                checked: hidden.clone(),
            }),
            before_close: Some(Rc::new(move |result, window, cx| {
                if result != DialogResult::Button(OK) {
                    return true;
                }
                let mut left = protected.borrow_mut();
                handler.make_writable(&mut left, cx);
                if left.is_empty() {
                    return true;
                }
                let options = AlertOptions {
                    title: failed_title.clone().into(),
                    message: failure(&left, cx),
                    default: 0,
                    options: vec!["OK".into()],
                    icon: AlertIcon::Error,
                    help: None,
                    do_not_ask: None,
                };
                AlertDialog::show(options, window, |_, _| {}, cx);
                dialog.update(cx, |dialog, cx| dialog.set_files(&left, window, cx));
                false
            })),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "vcs.readOnlyHandler.ReadOnlyStatusDialog", window, cx)),
            ..DialogOptions::new(title, content, content_size)
        };
        let root = self.root.clone();
        let on_close = move |result, cx: &mut App| {
            // `setToBeShown`: only by OK.
            if result == DialogResult::Button(OK) && hidden.get() {
                ProjectProperties::set(&root, SHOW_DIALOG, false.into());
            }
            closed(cx);
        };
        DialogWrapper::open(options, window, on_close, cx);
    }
}

/// The files whose texts the changes are to change.
pub(crate) fn edited_files(changes: &[FileChange]) -> Vec<MachinePathBuf> {
    let edited = |change: &FileChange| match change {
        FileChange::Edit { path, .. } => Some(path.clone()),
        _ => None,
    };
    changes.iter().filter_map(edited).collect()
}

/// `OperationStatusImpl.getReadonlyFilesMessage` of the files that are still protected (CoreBundle
/// `failed.to.make.file.writable.error.message` and `failed.to.make.the.following.files.writable.error.message`).
pub(crate) fn failed_message(paths: &[MachinePathBuf]) -> String {
    match paths {
        [path] => format!("Failed to make {} writable.", path.display()),
        paths => {
            let paths: String = paths.iter().map(|path| format!("\n{}", path.display())).collect();
            format!("Failed to make the following files writable:{paths}")
        }
    }
}

/// What `doOKAction` says of the files that it couldn't make writable.
fn failure(paths: &[MachinePathBuf], cx: &App) -> SharedString {
    let names: Vec<_> = paths.iter().take(NAMED_FILES).map(|path| path.display().to_string()).collect();
    let mut names = names.join("<br>");
    if paths.len() > NAMED_FILES {
        names += &ActionTexts::message(IDE, "handle.ro.file.status.failed.many.files", &[&paths.len().to_string()], cx).unwrap_or_default();
    }
    ActionTexts::message(IDE, "handle.ro.file.status.failed", &[&names], cx).unwrap_or_default()
}

/// The file of an editor.
pub(crate) struct FileAccess {
    pub handler: ReadonlyStatusHandler,
    pub path: MachinePathBuf,
}

impl WriteAccess for FileAccess {
    fn is_writable(&self) -> bool {
        !self.handler.protected.borrow().contains(&self.path) && !self.handler.is_cut_off(&self.path)
    }

    fn ask(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        editor.update(cx, |editor, cx| {
            let answered =
                |editor: &mut Editor, answer, window: &mut Window, cx: &mut Context<Editor>| editor.writing_answered(answer, window, cx);
            self.handler.ensure_writable(vec![self.path.clone()], editor, answered, window, cx);
        });
    }
}

/// `ReadOnlyStatusDialog`, a GUI Designer form. No version control that Jolt knows has files to check out before they are
/// edited, so only the file system's way can be chosen (`hasVcs`).
struct ReadOnlyStatusDialog {
    list: Entity<JbList>,
    /// The widest row.
    cell_width: Rc<Cell<f32>>,
    /// The list's width in the scroll pane.
    list_width: Rc<Cell<f32>>,
    changelist: Entity<ComboBox>,
    makes_active: bool,
}

/// The parts of the form's lower panel.
const USING_FILE_SYSTEM: usize = 0;
const USING_VCS: usize = 1;
const CHANGELIST: usize = 2;
const CHANGELIST_LABEL: usize = 3;
const MAKE_ACTIVE: usize = 4;

/// The form's texts.
struct Texts {
    file_system: SharedString,
    vcs: SharedString,
    changelist: SharedString,
    make_active: SharedString,
}

impl Texts {
    fn get(cx: &App) -> Self {
        let text = |key: &str| -> SharedString { control_text(IDE, key, &[], cx) };
        Self {
            file_system: text("radio.button.using.file.system"),
            vcs: text("radio.button.using.version.control.integration"),
            changelist: text("label.change.list.for.unlocked.files"),
            make_active: text("new.changelist.make.active.checkbox"),
        }
    }
}

impl ReadOnlyStatusDialog {
    fn new(files: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (cell_width, list_width) = (Rc::new(Cell::new(0.)), Rc::new(Cell::new(0.)));
        let list = Self::list(&files, &cell_width, &list_width, window, cx);
        let changelist = cx.new(|cx| {
            let mut combo = ComboBox::new(Vec::new(), 0, cx);
            combo.set_default_renderer();
            combo.set_enabled(false, cx);
            combo
        });
        Self { list, cell_width, list_width, changelist, makes_active: false }
    }

    /// `initFileList`.
    fn list(
        files: &[MachinePathBuf],
        cell_width: &Rc<Cell<f32>>,
        list_width: &Rc<Cell<f32>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<JbList> {
        let cells: Vec<_> = files.iter().map(|path| Rc::new(TargetCell::new(presentation(path), list_width, window, cx))).collect();
        cell_width.set(cells.iter().map(|cell| cell.width()).fold(0., f32::max));
        let height = cells.first().map_or(0., |cell| cell.height());
        let widths: Vec<_> = cells.iter().map(|cell| cell.width()).collect();
        let names: Vec<_> = files.iter().map(|path| presentation(path).text).collect();
        cx.new(|cx| {
            let paint = move |row: &jolt_ui::jb_list::ListRow, _: &mut Window, _: &mut App| cells[row.item].painter(row);
            let list = JbList::new(widths.len(), height, paint, cx).with_text(move |item| names[item].clone());
            let mut list = list.with_least_height(LIST_SIZE.1 as f32).with_default_border();
            list.set_cell_width(move |row, _, _| widths[row.item]);
            list
        })
    }

    fn set_files(&mut self, files: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.list = Self::list(files, &self.cell_width, &self.list_width, window, cx);
        cx.notify();
    }

    fn form(&self, window: &Window, cx: &App) -> GridForm {
        let texts = Texts::get(cx);
        let height = CheckBox::height(1, cx) as i32;
        let button = |text: &str| Size::new(CheckBox::width(text, window, cx) as i32, height);
        let both = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
        let grows = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_WANT_GROW;
        let radio = |row, text: &str| {
            let constraints = C::new(row, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, both, C::SIZEPOLICY_FIXED);
            Item::new(constraints.with_preferred_size(RADIO_SIZE), button(text), button(text))
        };
        let combo_height = jolt_ui::form::field_height(cx) as i32;
        let combo = Size::new(self.changelist.read(cx).preferred_width(window, cx) as i32, combo_height);
        let least_combo = Size::new(combo_box::minimum_width(cx) as i32, combo_height);
        let label = label_size(&texts.changelist, window, cx);
        let active = button(&texts.make_active);
        let fixed = C::SIZEPOLICY_FIXED;
        let options = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(2, 4, Insets::all(0), -1, -1),
            insets: Insets::all(0),
            items: vec![
                radio(0, &texts.file_system),
                radio(1, &texts.vcs),
                Item::new(C::new(1, 2, 1, 1, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, fixed), least_combo, combo),
                Item::new(C::new(1, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_NONE, fixed, fixed).with_preferred_size(LABEL_SIZE), label, label),
                Item::new(C::new(1, 3, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, both, fixed), active, active),
            ],
        };
        // The list's preferred size is its own; its scroll pane goes by its rows (`JBViewport`).
        let (_, rows) = self.list.read(cx).preferred_viewport_size(0., cx);
        let (least_width, least_height) = JbList::scroll_pane_minimum_size();
        let list = Item::new(
            C::new(0, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, grows, grows),
            Size::new(least_width as i32, least_height as i32),
            Size::new(LIST_SIZE.0 + 2, rows as i32 + 2),
        );
        GridForm::new(2, 1, vec![list, Item::grid(C::new(1, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, both, both), options)])
    }

    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let layout = self.form(window, cx).layout(area);
        let texts = Texts::get(cx);
        let pane = bounds(&layout, 0);
        self.list_width.set(pane.map_or(0., |pane| pane.width as f32 - 2.));
        let part = |index| nested_bounds(&layout, 1, index);
        let this = cx.weak_entity();
        let active = CheckBox::new("make-active", texts.make_active, self.makes_active).on_toggle(move |makes_active, _, cx| {
            this.update(cx, |this, cx| {
                this.makes_active = makes_active;
                cx.notify();
            })
            .ok();
        });
        gpui::div()
            .relative()
            .size_full()
            .children(place(pane, self.list.clone()))
            .children(place(part(USING_FILE_SYSTEM), CheckBox::radio("using-file-system", texts.file_system, true)))
            .children(place(part(USING_VCS), CheckBox::radio("using-vcs", texts.vcs, false).enabled(false)))
            .children(place_combo(part(CHANGELIST), &self.changelist, cx))
            .children(label(texts.changelist, part(CHANGELIST_LABEL), cx))
            .children(place(part(MAKE_ACTIVE), active))
    }
}

/// `createPresentableFileInfos`.
fn presentation(path: &MachinePath) -> TargetPresentation {
    TargetPresentation {
        icon: crate::project_view::file_icon_for(path),
        text: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        container: None,
        location: path.parent().map(|parent| parent.display().to_string()),
        location_icon: None,
    }
}

impl Render for ReadOnlyStatusDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn only_files_that_exist_and_cannot_be_written_are_asked_about(cx: &mut gpui::TestAppContext) {
        let protected = |paths: &[MachinePathBuf], cx: &mut gpui::TestAppContext| {
            let kinds = cx.update(|cx| Kinds::read(&paths[4], paths.to_vec(), cx));
            crate::test_support::wait(kinds, cx).protected(paths)
        };
        let folder = std::env::temp_dir().join(format!("jolt-read-only-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (locked, open) = (folder.join("locked"), folder.join("open"));
        for path in [&locked, &open] {
            std::fs::write(path, "").unwrap();
        }
        let lock = |is_read_only| {
            let mut permissions = std::fs::metadata(&locked).unwrap().permissions();
            permissions.set_readonly(is_read_only);
            std::fs::set_permissions(&locked, permissions).unwrap();
        };
        lock(true);
        let paths = [locked.clone(), open, locked.clone(), folder.join("missing"), folder.clone()].map(MachinePathBuf::from);
        assert_eq!(protected(&paths, cx), [locked.clone()]);
        assert_eq!(failed_message(&[locked.clone().into()]), format!("Failed to make {} writable.", locked.display()));
        lock(false);
        assert!(protected(&paths, cx).is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
