// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/vfs/encoding/FileEncodingConfigurable.java
// - platform/lang-impl/src/com/intellij/openapi/vfs/encoding/FileEncodingConfigurableUI.kt
// - platform/lang-impl/src/com/intellij/util/ui/tree/PerFileConfigurableBase.java
// - platform/lang-impl/src/com/intellij/util/ui/tree/PerFileConfigurableBaseUi.kt

//! Editor | File Encodings: the encodings of the project's files.

use std::cell::{Cell as Shared, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _,
    Subscription, Window, canvas, div, px,
};
use jolt_actions::strip_mnemonic;
use jolt_editor::charset::Charset;
use jolt_ui::ActiveTheme as _;
use jolt_ui::answers;
use jolt_ui::browse_field::{Browse, choose_paths, initial_folder};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::combo_box::ComboBox;
use jolt_ui::combo_box_button::ComboBoxButton;
use jolt_ui::editable_table::{CellKind, EditableModel, EditableTable};
use jolt_ui::files::FileKind;
use jolt_ui::list_popup::PopupChain;
use jolt_ui::strings::{natural_compare, shorten_text_with_ellipsis};
use jolt_ui::table::{CellState, Table, TableColumn, TableLook};
use jolt_ui::table_sorting::{Sorting, collate};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::tree::CellPainter;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::encoding_choice::{self, Refusal, Subject, Target, chosen, message};
use crate::encodings::{self, ApplyEncodings, BomForNewFiles, Encodings, EncodingsApplied};
use crate::form::{Cell, Padding, Row, SMALL_GAP, SMALL_ROW_GAP, layout};

pub const ID: &str = "File.Encoding";

const PATH: usize = 0;
const ENCODING: usize = 1;
/// `TableColumn`'s width unless set.
const COLUMN_WIDTH: f32 = 75.;
/// The widest that the encodings' names make their column at least.
const MOST_NAME_WIDTH: f32 = 300.;
const FOLDER_ICON: &str = "expui/nodes/folder.svg";
/// `updateText`: how much of an encoding's name its button shows.
const MOST_CHARACTERS: usize = 40;
const PRODUCT: &str = "Jolt";

/// The icon of a file by its path, which the workbench knows.
pub struct FileIcons(pub fn(&MachinePath) -> &'static str);

impl Global for FileIcons {}

/// The encodings that aren't those of single files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Default {
    Global,
    Project,
    Properties,
}

/// What the page shows, or what is chosen.
#[derive(Clone, PartialEq)]
struct Values {
    global: Option<Charset>,
    /// Only of the files that there are (`getAllMappings`).
    encodings: Encodings,
}

impl Values {
    fn read(root: Option<&MachinePath>) -> Self {
        let encodings = root.map(encodings::of_project).unwrap_or_default();
        Self { global: encodings::global(), encodings }
    }

    fn with_those_there(mut self, looked: &HashMap<MachinePathBuf, Looked>) -> Self {
        self.encodings.files.retain(|path, _| looked.get(path).is_some_and(|looked| looked.kind != FileKind::Missing));
        self
    }

    fn of(&self, what: Default) -> Option<Charset> {
        match what {
            Default::Global => self.global,
            Default::Project => self.encodings.project,
            Default::Properties => self.encodings.properties,
        }
    }

    fn set(&mut self, what: Default, charset: Option<Charset>) {
        match what {
            Default::Global => self.global = charset,
            Default::Project => self.encodings.project = charset,
            Default::Properties => self.encodings.properties = charset,
        }
    }
}

/// What the worker tells of a path.
#[derive(Default)]
struct Looked {
    kind: FileKind,
    /// Why the file's encoding can't be another.
    refusal: Option<Refusal>,
}

fn look(paths: Vec<MachinePathBuf>, cx: &App) -> impl Future<Output = HashMap<MachinePathBuf, Looked>> + 'static {
    let files = jolt_ui::files::get(cx);
    async move {
        let kinds = files.kinds(paths.clone()).await;
        let looks = paths.into_iter().zip(kinds).map(|(path, kind)| {
            let has_refusals = kind == FileKind::File && encoding_choice::may_refuse(&path);
            let read = has_refusals.then(|| files.read(path.clone()));
            async move {
                let bytes = match read {
                    Some(read) => read.await,
                    None => None,
                };
                let refusal = bytes.and_then(|bytes| Subject::of(&path, bytes)?.refusal());
                (path, Looked { kind, refusal })
            }
        });
        futures::future::join_all(looks).await.into_iter().collect()
    }
}

/// A row of the table.
struct Mapping {
    path: MachinePathBuf,
    charset: Charset,
    is_folder: bool,
    /// Why the file's encoding can't be another.
    refusal: Option<SharedString>,
}

impl Mapping {
    fn new(path: MachinePathBuf, charset: Charset, looked: &Looked, cx: &App) -> Self {
        let refusal = looked.refusal.as_ref().map(|refusal| refusal.text(cx));
        Self { path, charset, is_folder: looked.kind == FileKind::Folder, refusal }
    }

    /// `renderValue`.
    fn encoding(&self) -> String {
        match &self.refusal {
            Some(refusal) => format!("{} ({refusal})", self.charset.name()),
            None => self.charset.name().to_owned(),
        }
    }
}

/// The table's rows (`MyModel`).
struct Mappings {
    /// In the natural order of their paths.
    rows: Vec<Mapping>,
    root: Option<MachinePathBuf>,
    /// Paths that were typed in the place of others, whose files are to be looked at (`setValueAt` has nothing to do so with).
    typed: Vec<(MachinePathBuf, MachinePathBuf)>,
}

impl Mappings {
    /// `renderTarget`: the folder's path, from the project's on, and the name.
    fn target(&self, mapping: &Mapping) -> (Option<String>, String) {
        let parent = mapping.path.parent().map(|parent| {
            let (parent, root) = (parent.to_string_lossy(), self.root.as_ref().map(|root| root.to_string_lossy()));
            let in_project = root.and_then(|root| parent.strip_prefix(&*root).map(|rest| format!("...{rest}")));
            format!("{}{}", in_project.unwrap_or_else(|| parent.into_owned()), std::path::MAIN_SEPARATOR)
        });
        (parent, mapping.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }

    /// `fireTableDataChanged`.
    fn changed(&mut self) {
        self.rows.sort_by(|a, b| natural_compare(&a.path.to_string_lossy(), &b.path.to_string_lossy()));
    }

    /// How `TableRowSorter` compares two rows: by what a column shows of them.
    fn compare(&self, column: usize, row: usize, other: usize) -> Ordering {
        let text = |row: usize| {
            let (parent, name) = self.target(&self.rows[row]);
            let text = if column == PATH { parent.unwrap_or_default() + &name } else { self.rows[row].encoding() };
            text.to_lowercase()
        };
        collate(&text(row), &text(other))
    }

    fn set(&mut self, encodings: &Encodings, looked: &HashMap<MachinePathBuf, Looked>, cx: &App) {
        let row = |(path, charset): (&MachinePathBuf, &Charset)| Some(Mapping::new(path.clone(), *charset, looked.get(path)?, cx));
        self.rows = encodings.files.iter().filter_map(row).collect();
        self.changed();
    }

    fn cell(&self, mapping: &Mapping, column: usize, state: Option<&CellState>, height: f32, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let usual = state.map_or_else(|| jolt_ui::current_theme::table::foreground(theme), |state| state.foreground);
        let grey = match state {
            Some(state) if state.selected => state.foreground,
            _ => theme.color_or("Label.infoForeground", 0x73767C),
        };
        let cell = ColoredCell::new(height).table_border();
        if column == ENCODING {
            let color = if mapping.refusal.is_some() { grey } else { usual };
            return cell.append(Fragment::new(mapping.encoding(), color));
        }
        let icon = match cx.try_global::<FileIcons>() {
            _ if mapping.is_folder => FOLDER_ICON,
            Some(icons) => (icons.0)(&mapping.path),
            None => "expui/fileTypes/text.svg",
        };
        let cell = cell.icon(icon).icon_background(jolt_ui::current_theme::table::background(theme));
        let (parent, name) = self.target(mapping);
        cell.append_all(parent.map(|parent| Fragment::new(parent, grey))).append(Fragment::new(name, usual))
    }
}

impl EditableModel for Mappings {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        if column == PATH { CellKind::Path(Browse::Any) } else { CellKind::Choice }
    }

    fn text(&self, row: usize, column: usize) -> String {
        let mapping = &self.rows[row];
        if column == PATH { mapping.path.to_string_lossy().into_owned() } else { mapping.charset.name().to_owned() }
    }

    fn button_text(&self, row: usize, column: usize) -> String {
        strip_mnemonic(&self.text(row, column))
    }

    /// `getCellEditorValue`: a path without a file changes nothing.
    fn set_text(&mut self, row: usize, column: usize, text: String) {
        let mapping = &mut self.rows[row];
        if column == ENCODING {
            mapping.charset = Charset::named(&text).unwrap_or(mapping.charset);
        } else if MachinePath::new(&text) != mapping.path {
            self.typed.push((mapping.path.clone(), text.into()));
        }
    }

    fn remove_row(&mut self, row: usize) {
        self.rows.remove(row);
    }

    fn is_editable(&self, row: usize, column: usize) -> bool {
        column == PATH || self.rows[row].refusal.is_none()
    }

    fn painter(&self, row: usize, column: usize, state: &CellState, height: f32, cx: &App) -> Option<CellPainter> {
        let cell = self.cell(&self.rows[row], column, Some(state), height, cx);
        let matcher = state.speed_search.as_deref().filter(|_| column == PATH);
        Some(jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 0, matcher)))
    }

    fn width(&self, row: usize, column: usize, window: &Window, cx: &App) -> Option<f32> {
        Some(self.cell(&self.rows[row], column, None, Table::bordered_row_height(cx), cx).preferred_width(window, cx))
    }
}

pub struct FileEncodingsPage {
    root: Option<MachinePathBuf>,
    /// All but the files' encodings, which the table has.
    shown: Values,
    saved: Values,
    mappings: Rc<RefCell<Mappings>>,
    table: Entity<EditableTable>,
    bom: Entity<ComboBox>,
    /// The page's size, from the last paint.
    size: Rc<Shared<gpui::Size<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

fn title(what: Default, cx: &App) -> SharedString {
    match what {
        Default::Global => format!("{}:", message("file.encoding.option.global.encoding", &[], cx)).into(),
        Default::Project => format!("{}:", message("file.encoding.option.project.encoding", &[], cx)).into(),
        Default::Properties => message("editbox.default.encoding.for.properties.files", &[], cx),
    }
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<_> = [Default::Global, Default::Project, Default::Properties].map(|what| title(what, cx)).into();
    let keys = ["checkbox.transparent.native.to.ascii.conversion", "file.encoding.option.create.utf8.files"];
    hits.extend(keys.map(|key| message(key, &[], cx)));
    hits
}

impl FileEncodingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let root = cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone());
        let saved = Values::read(root.as_deref()).with_those_there(&HashMap::new());
        let mappings = Rc::new(RefCell::new(Mappings { rows: Vec::new(), root: root.clone(), typed: Vec::new() }));
        let table = Self::table(&mappings, cx);
        let bom = cx.new(|cx| {
            let names = BomForNewFiles::ALL.map(|option| SharedString::from(option.name())).into();
            let mut bom = ComboBox::new(names, Self::bom_index(&saved), cx);
            bom.set_default_renderer();
            bom
        });
        let subscriptions = vec![
            cx.observe(&table, |this, _, cx| this.table_changed(cx)),
            cx.observe(&bom, |this, bom, cx| {
                this.shown.encodings.bom_for_new_files = BomForNewFiles::ALL[bom.read(cx).selected()];
                cx.notify();
            }),
            cx.observe_global::<EncodingsApplied>(|this, cx| {
                this.read(cx, |this, saved, _, cx| {
                    this.saved = saved;
                    cx.notify();
                });
            }),
        ];
        let mut this = Self { root, shown: saved.clone(), saved, mappings, table, bom, size: Rc::default(), _subscriptions: subscriptions };
        this.reset(cx);
        this
    }

    /// Reads what is saved, of the files that there are (`getAllMappings`).
    fn read(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Values, HashMap<MachinePathBuf, Looked>, &mut Context<Self>) + 'static,
    ) {
        let values = Values::read(self.root.as_deref());
        let looked = look(values.encodings.files.keys().cloned().collect(), cx);
        answers::detach(answers::then(looked, self, cx, move |this, looked, cx| {
            then(this, values.with_those_there(&looked), looked, cx);
        }));
    }

    fn bom_index(values: &Values) -> usize {
        BomForNewFiles::ALL.iter().position(|option| *option == values.encodings.bom_for_new_files).unwrap_or_default()
    }

    /// `setupPerFileTable`.
    fn table(mappings: &Rc<RefCell<Mappings>>, cx: &mut Context<Self>) -> Entity<EditableTable> {
        let columns = vec![
            TableColumn::new(message("file.encoding.option.path.column", &[], cx), COLUMN_WIDTH),
            TableColumn::new(message("file.encoding.option.encoding.column", &[], cx), COLUMN_WIDTH),
        ];
        let page = cx.weak_entity();
        let model = mappings.clone();
        cx.new(|cx| {
            let look = TableLook { reorderable: false, row_height: Some(Table::bordered_row_height(cx)), ..TableLook::default() };
            let mut table = EditableTable::with_look(columns, model.clone(), look, cx);
            table.set_multiple_selection(cx);
            let (searched, sorted) = (model.clone(), model.clone());
            // The most columns of a plain `TableRowSorter`.
            let sorting = Sorting::new(|_| true, move |column, row, other, _| sorted.borrow().compare(column, row, other)).most_keys(3);
            table.table().update(cx, |table, cx| table.set_sorting(Some(sorting.by(PATH, false)), cx));
            table.set_search_text(
                move |row, _| {
                    let mappings = searched.borrow();
                    mappings.rows.get(row).map(|mapping| mapping.path.to_string_lossy().into_owned())
                },
                cx,
            );
            table.on_choose(move |row, _, bounds, window, cx| {
                let (path, is_folder) = {
                    let mapping = &model.borrow().rows[row];
                    (mapping.path.clone(), mapping.is_folder)
                };
                let choose = |this: &mut Self, charset: Option<Charset>, window: &mut Window, cx: &mut Context<Self>| {
                    if let Some(charset) = charset {
                        this.table.update(cx, |table, cx| table.choose(charset.name(), window, cx));
                    }
                };
                page.update(cx, |page, cx| {
                    if is_folder {
                        return page.show_encodings(Target::Folder(path), bounds, choose, window, cx);
                    }
                    let read = jolt_ui::files::get(cx).read(path.clone());
                    answers::detach(answers::then_in(read, page, window, cx, move |page, bytes, window, cx| {
                        if let Some(subject) = bytes.and_then(|bytes| Subject::of(&path, bytes)) {
                            page.show_encodings(Target::File(Rc::new(subject)), bounds, choose, window, cx);
                        }
                    }));
                })
                .ok();
            });
            table.table().update(cx, |table, cx| {
                table.set_empty_text(message("file.encodings.not.configured", &[], cx), cx);
            });
            table
        })
    }

    /// The columns' least widths: twice their names', and for the encodings the widest name's.
    fn limit_columns(&self, window: &Window, cx: &mut Context<Self>) {
        let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
        let size = cx.theme().ui_font_size;
        let width = |text: &str| f32::from(java_string_width(text, &font, size, window));
        let names = ["file.encoding.option.path.column", "file.encoding.option.encoding.column"].map(|key| message(key, &[], cx));
        let widest = Charset::all().into_iter().map(|charset| width(charset.name())).fold(2. * width(&names[ENCODING]), f32::max);
        let least = [2. * width(&names[PATH]), if widest < MOST_NAME_WIDTH { widest } else { 0. }];
        let table = self.table.read(cx).table().clone();
        table.update(cx, |table, cx| table.set_least_widths(&least, cx));
    }

    fn table_changed(&mut self, cx: &mut Context<Self>) {
        let typed = std::mem::take(&mut self.mappings.borrow_mut().typed);
        if !typed.is_empty() {
            let looked = look(typed.iter().map(|(_, path)| path.clone()).collect(), cx);
            answers::detach(answers::then(looked, self, cx, move |this, looked, cx| {
                for (old, new) in typed {
                    let Some(looked) = looked.get(&new).filter(|looked| looked.kind != FileKind::Missing) else { continue };
                    if let Some(mapping) = this.mappings.borrow_mut().rows.iter_mut().find(|mapping| mapping.path == old) {
                        *mapping = Mapping::new(new, mapping.charset, looked, cx);
                    }
                }
                this.table.update(cx, |_, cx| cx.notify());
            }));
        }
        cx.notify();
    }

    /// What the page shows (`getNewMappings`).
    fn values(&self) -> Values {
        let mut values = self.shown.clone();
        values.encodings.files = self.mappings.borrow().rows.iter().map(|mapping| (mapping.path.clone(), mapping.charset)).collect();
        values
    }

    pub fn is_modified(&self, _: &App) -> bool {
        self.values() != self.saved
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let values = self.values();
        if values.global != encodings::global() {
            encodings::set_global(values.global);
        }
        if let Some((root, apply)) = self.root.as_deref().zip(cx.try_global::<ApplyEncodings>().map(|apply| apply.0)) {
            apply(root, values.encodings, cx);
        }
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.read(cx, Self::show);
    }

    fn show(&mut self, saved: Values, looked: HashMap<MachinePathBuf, Looked>, cx: &mut Context<Self>) {
        self.saved = saved;
        self.shown = self.saved.clone();
        self.mappings.borrow_mut().set(&self.saved.encodings, &looked, cx);
        let index = Self::bom_index(&self.saved);
        self.bom.update(cx, |bom, cx| bom.set_selected(index, cx));
        self.table.update(cx, |table, cx| {
            // The places stay selected, whichever rows are there now.
            let places: Vec<usize> = table.table().read(cx).selection().rows().collect();
            table.rows_changed(cx);
            table.table().clone().update(cx, |table, cx| {
                let rows: Vec<usize> = places.into_iter().map(|place| table.row_at_place(place)).collect();
                table.select_rows(&rows, cx);
            });
        });
        cx.notify();
    }

    /// `createValueEditorActionListPopup`: the encodings for `target`, underneath the button at `button`.
    fn show_encodings(
        &mut self,
        target: Target,
        button: Bounds<Pixels>,
        choose: fn(&mut Self, Option<Charset>, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        let entries = move |group: Option<&str>, cx: &App| target.entries(group, root.as_deref(), cx);
        let position = window.bounds().origin + ComboBoxButton::popup_point(button, cx);
        let (page, dialog) = (cx.weak_entity(), window.window_handle());
        let perform = move |id: SharedString, cx: &mut App| {
            let Some(charset) = chosen(&id) else { return };
            let page = page.clone();
            // Once the popup's windows are gone.
            cx.defer(move |cx| {
                let choose = |window: &mut Window, cx: &mut App| _ = page.update(cx, |page, cx| choose(page, charset, window, cx));
                dialog.update(cx, |_, window, cx| choose(window, cx)).ok();
            });
        };
        PopupChain::open_groups_at(None, entries, move |_, _| position, window, perform, cx);
    }

    /// The button with an encoding that isn't one of a file.
    fn default_button(&self, what: Default, window: &Window, cx: &mut Context<Self>) -> Cell {
        // Properties files are in UTF-8 unless `properties.file.encoding.legacy.support` is on.
        let none = if what == Default::Properties { "encoding.name.properties.default" } else { "encoding.name.system.default" };
        let text = self
            .shown
            .of(what)
            .map_or_else(|| message(none, &[encodings::system().name()], cx), |charset| strip_mnemonic(charset.name()).into());
        let page = cx.weak_entity();
        let open = move |button: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let choose: fn(&mut Self, Option<Charset>, &mut Window, &mut Context<Self>) = match what {
                Default::Global => |this, charset, _, cx| this.set_default(Default::Global, charset, cx),
                Default::Project => |this, charset, _, cx| this.set_default(Default::Project, charset, cx),
                Default::Properties => |this, charset, _, cx| this.set_default(Default::Properties, charset, cx),
            };
            page.update(cx, |page, cx| page.show_encodings(Target::Default, button, choose, window, cx)).ok();
        };
        let text = shorten_text_with_ellipsis(&text, MOST_CHARACTERS, 0);
        ComboBoxButton::new(("default-encoding", what as usize), None, text, open).action_cell(window, cx)
    }

    fn set_default(&mut self, what: Default, charset: Option<Charset>, cx: &mut Context<Self>) {
        self.shown.set(what, charset);
        // The mappings' `commit`, which selects no row any more (`fireTableDataChanged`); that of properties files does nothing.
        if what != Default::Properties {
            self.table.update(cx, |table, cx| table.rows_changed(cx));
        }
        cx.notify();
    }

    /// `getNewMapping`: that of the closest folder, else the project's, all projects' for a file in it, or the one the file has.
    fn new_mapping(&self, path: &MachinePath) -> Charset {
        let mappings = self.mappings.borrow();
        let of_folder = mappings.rows.iter().rev().find(|mapping| path.starts_with(&mapping.path)).map(|mapping| mapping.charset);
        let is_in_project = self.root.as_ref().is_some_and(|root| path.starts_with(root));
        let of_all = self.shown.global.filter(|_| is_in_project);
        of_folder.or(self.shown.encodings.project).or(of_all).unwrap_or_else(|| encodings::of(path))
    }

    /// `doAddAction`.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.stop(false, cx));
        let page = cx.weak_entity();
        let chosen = move |paths: Vec<MachinePathBuf>, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| page.add_files(paths, cx)).ok();
        };
        let selected = self.table.read(cx).table().read(cx).selected_rows().first().copied();
        let directory = selected.and_then(|row| initial_folder(&self.mappings.borrow().rows.get(row)?.path, cx));
        choose_paths(Browse::Any, true, None, directory, window, cx, chosen);
    }

    /// `doAddFiles`.
    fn add_files(&mut self, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let looked = look(paths.clone(), cx);
        answers::detach(answers::then(looked, self, cx, move |this, looked, cx| this.add_looked(&paths, &looked, cx)));
    }

    fn add_looked(&mut self, paths: &[MachinePathBuf], looked: &HashMap<MachinePathBuf, Looked>, cx: &mut Context<Self>) {
        for path in paths {
            if self.mappings.borrow().rows.iter().any(|mapping| mapping.path == *path) {
                continue;
            }
            let Some(looked) = looked.get(path) else { continue };
            let mapping = Mapping::new(path.clone(), self.new_mapping(path), looked, cx);
            self.mappings.borrow_mut().rows.push(mapping);
        }
        let rows: Vec<usize> = {
            let mut mappings = self.mappings.borrow_mut();
            mappings.changed();
            (0..mappings.rows.len()).filter(|row| paths.contains(&mappings.rows[*row].path)).collect()
        };
        self.table.update(cx, |table, cx| table.rows_changed_to(&rows, cx));
        cx.notify();
    }

    /// `doRemoveAction`: no row is selected after it, as the page has no question about what is in a folder (`OVERRIDE_QUESTION`).
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.remove_selected(window, cx);
            self.mappings.borrow_mut().changed();
            table.rows_changed(cx);
        });
    }

    /// The table with its buttons, `height` high.
    fn mappings_cell(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Cell {
        let selected = self.table.read(cx).table().read(cx).selection().rows().count();
        let table = ToolbarDecorator::new("file-encodings", &self.table, cx)
            .button(DecoratorButton::Add, true, cx.listener(|this, _, window, cx| this.add(window, cx)))
            .button(DecoratorButton::Remove, selected > 0, cx.listener(|this, _, window, cx| this.remove(window, cx)))
            .button(
                DecoratorButton::Edit,
                selected == 1,
                cx.listener(|this, _, window, cx| this.table.update(cx, |table, cx| table.browse_selected(PATH, window, cx))),
            );
        Cell::new(div().w(px(width)).h(px(height)).child(table), width, height, Padding::default(), None)
    }

    /// The page's rows, with the table as high as given.
    fn rows(&self, table_height: f32, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let width = f32::from(self.size.get().width);
        let caption = message("encodings.dialog.caption", &[PRODUCT], cx);
        let of_files = vec![
            Row::labeled(title(Default::Global, cx), vec![self.default_button(Default::Global, window, cx)]),
            Row::labeled(title(Default::Project, cx), vec![self.default_button(Default::Project, window, cx)]),
            Row::new(vec![self.mappings_cell(width, table_height, cx)]),
            Row::comment(caption, false),
        ];
        let text = message("checkbox.transparent.native.to.ascii.conversion", &[], cx);
        let check_box_width = CheckBox::width(&text, window, cx);
        let check_box = CheckBox::new("native-to-ascii", text.clone(), false).unported();
        let label = message("file.encoding.option.create.utf8.files", &[], cx);
        let label_width = Cell::label(label.clone(), window, cx).width;
        let bom = Cell::combo(self.bom.clone(), self.bom.read(cx).preferred_width(window, cx));
        let explanation = match self.shown.encodings.bom_for_new_files {
            BomForNewFiles::Always => "file.encoding.option.warning.always",
            BomForNewFiles::Never => "file.encoding.option.warning.never",
            BomForNewFiles::WindowsOnly => "file.encoding.option.warning.windows.only",
        };
        vec![
            Row::new(vec![Cell::panel(of_files, Some(width), window, cx)]).bottom_gap(SMALL_ROW_GAP),
            Row::labeled(title(Default::Properties, cx), vec![self.default_button(Default::Properties, window, cx)]),
            Row::new(vec![Cell::checkbox(check_box, check_box_width).searchable(text)]).indent(1).bottom_gap(SMALL_ROW_GAP),
            Row::labeled(label, vec![bom]).independent(),
            Row::comment_at(message(explanation, &[PRODUCT], cx), label_width + SMALL_GAP),
        ]
    }

    pub fn minimum_width(&self, _: &Window, _: &App) -> f32 {
        ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size()).width
    }
}

impl Render for FileEncodingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.limit_columns(window, cx);
        // `resizableRow`: the table takes the height that the other rows leave.
        let (_, _, others) = layout(self.rows(0., window, cx), None, window, cx);
        let least = ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size()).height;
        let height = (f32::from(self.size.get().height) - others).max(least);
        let (form, _, _) = layout(self.rows(height, window, cx), None, window, cx);
        let (size, page) = (self.size.clone(), cx.weak_entity());
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if size.replace(bounds.size) != bounds.size {
                let page = page.clone();
                window.on_next_frame(move |_, cx| _ = page.update(cx, |_, cx| cx.notify()));
            }
        };
        div().relative().size_full().child(canvas(measure, |_, _, _, _| ()).absolute().size_full()).child(form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_rows() {
        let mapping = |path: &str, charset| Mapping { path: path.into(), charset, is_folder: false, refusal: None };
        let rows =
            vec![mapping("/p/b10.txt", Charset::UTF_8), mapping("/p/b9.txt", Charset::ISO_8859_1), mapping("/q/a.txt", Charset::UTF_16)];
        let mut mappings = Mappings { rows, root: Some("/p".into()), typed: Vec::new() };
        mappings.changed();
        // The rows keep the natural order, but the table sorts in its own.
        assert_eq!(mappings.rows[0].path, MachinePath::new("/p/b9.txt"));
        assert_eq!(mappings.rows[1].path, MachinePath::new("/p/b10.txt"));
        assert_eq!(mappings.compare(PATH, 0, 1), Ordering::Greater);
        assert_eq!(mappings.compare(ENCODING, 0, 1), Ordering::Less);
        let folder = format!("...{}", std::path::MAIN_SEPARATOR);
        assert_eq!(mappings.target(&mappings.rows[1]), (Some(folder), "b10.txt".to_owned()));
    }
}
