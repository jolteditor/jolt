//! Opening a folder of a server as a project: the folders in columns, beside places to start at, and a field for a path. Jolt's own;
//! a folder of this computer is chosen in the system's dialog.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px, size,
};
use jolt_git::Progress;
use jolt_protocol::{BrowseFolders, BrowsedFolder, FindRepositoryFolders, FolderInside, MachineDescription, MakeFolder};
use jolt_ui::browse_field;
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::dialog::{self, DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};
use jolt_ui::form::{BorderedField, Outline};
use jolt_ui::icons::{general, nodes};
use jolt_ui::jb_list::{JbList, ListRow, ListSelectionChanged, RowDoubleClicked};
use jolt_ui::link_label::LinkLabel;
use jolt_ui::segmented_button::{Segment, SegmentedButton};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::{Machine, MachinePathBuf, WorkerPath};

use crate::no_project::connection_text;
use crate::project_sidebar::{BRANCH, error_foreground, machine_name};
use crate::workers::servers::{self, Standing};
use crate::{projects_window, workers};

const WIDTH: f32 = 740.;
const INNER: f32 = WIDTH - 2. * INSET_X;
const HEAD: f32 = 40.;
const AREA: f32 = 316.;
const PLACES: f32 = 150.;
/// The most columns that show, the ones farthest in.
const COLUMNS: usize = 3;
const ROW_HEIGHT: f32 = 24.;
const GAP: f32 = 6.;
const LABEL_WIDTH: f32 = 40.;
/// A text field's focus room (`Cell::field`).
const FOCUS: f32 = 3.;
const FIELD_ROW: f32 = 40.;
/// The button that opens the folder.
const OPEN: usize = 1;

/// Where folders are on the server.
struct Places {
    /// The user's own.
    home: WorkerPath,
    /// One, or a drive for each letter.
    roots: Vec<WorkerPath>,
}

/// The folders in one, in a list.
struct Column {
    folder: WorkerPath,
    /// None until they are there.
    shown: Option<Rc<Vec<FolderInside>>>,
    error: Option<SharedString>,
    list: Entity<JbList>,
}

struct OpenFolderDialog {
    machines: Vec<Machine>,
    machine: Machine,
    /// Of `machine`, once it has said that.
    description: Option<Places>,
    /// The folders with several repositories.
    repositories: Vec<WorkerPath>,
    places: Entity<JbList>,
    columns: Vec<Column>,
    listed: HashMap<WorkerPath, BrowsedFolder>,
    chosen: Option<WorkerPath>,
    path: Entity<TextField>,
    /// What the field got from the columns.
    filled_in: String,
    /// The name of a new folder while it is typed.
    new_folder: Option<Entity<TextField>>,
    error: Option<SharedString>,
    is_done: bool,
    /// Where it starts, if not in the user's own folder.
    start: Option<WorkerPath>,
}

/// Asks for a folder of a server, and opens it.
pub(crate) fn show(machine: Option<&Machine>, window: &mut Window, cx: &mut App) {
    if dialog::has_modal(cx) {
        return;
    }
    let machines = servers::machines();
    let Some(machine) = machine.or(machines.first()).cloned() else { return };
    let title =
        if machines.len() > 1 { "Open Folder on a Machine".to_owned() } else { format!("Open Folder on {}", machine_name(&machine)) };
    let content = cx.new(|cx| OpenFolderDialog::new(machines, machine, None, window, cx));
    show_dialog(title, "Open", content, window, cx, |chosen, _, cx| {
        if let Some(root) = chosen.into_iter().next() {
            crate::open_project(root, projects_window::Showing::Active, |_, _, _| {}, cx);
        }
    });
}

/// Asks for a folder on the server of `start`, at first that one, for a field of a dialog ([`browse_field::ServerChooser`]).
pub(crate) fn choose(start: MachinePathBuf, window: &mut Window, cx: &mut App, chosen: browse_field::Chosen) {
    let machine = start.machine();
    let title = format!("Select Folder on {}", machine_name(&machine));
    let content = cx.new(|cx| OpenFolderDialog::new(vec![machine.clone()], machine, Some(workers::folder(&start)), window, cx));
    show_dialog(title, "Select", content, window, cx, chosen);
}

fn show_dialog(
    title: String,
    opens: &'static str,
    content: Entity<OpenFolderDialog>,
    window: &mut Window,
    cx: &mut App,
    chosen: impl FnOnce(Vec<MachinePathBuf>, &mut Window, &mut App) + 'static,
) {
    let height = AREA + FIELD_ROW + if content.read(cx).machines.len() > 1 { HEAD } else { 0. };
    let (result, asker) = (content.clone(), window.window_handle());
    let (enabled, named, text, closes) = (content.downgrade(), content.downgrade(), content.downgrade(), content.clone());
    let options = DialogOptions {
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default(opens)
                .label_when(move |cx| {
                    let is_new = text.upgrade().is_some_and(|dialog| dialog.read(cx).new_folder.is_some());
                    if is_new { "Create".into() } else { opens.into() }
                })
                .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).goes_on(cx))),
        ],
        left_buttons: vec![
            DialogButton::new("New Folder\u{2026}")
                .enabled_when(move |cx| named.upgrade().is_some_and(|dialog| dialog.read(cx).takes_folder())),
        ],
        focus: Some(content.read(cx).path.focus_handle(cx)),
        resizable: false,
        before_close: Some(Rc::new(move |result, window, cx| {
            closes.update(cx, |dialog, cx| {
                match result {
                    DialogResult::Button(OPEN) => dialog.go_on(window, cx),
                    DialogResult::Left(_) => dialog.name_folder(window, cx),
                    // Escape ends the naming first.
                    _ if dialog.new_folder.is_some() => dialog.new_folder = None,
                    _ => dialog.is_done = true,
                }
                cx.notify();
                dialog.is_done
            })
        })),
        ..DialogOptions::new(title, content, size(INNER, height))
    };
    let answered = move |closed: DialogResult, cx: &mut App| {
        let dialog = result.read(cx);
        let folder = dialog.chosen.as_ref().filter(|_| closed == DialogResult::Button(OPEN)).map(|folder| dialog.machine.path(folder));
        // What asked may be gone.
        asker.update(cx, |_, window, cx| chosen(folder.into_iter().collect(), window, cx)).ok();
    };
    DialogWrapper::open(options, window, answered, cx);
}

/// The text that all of `names` begin with.
fn common_start<'a>(mut names: impl Iterator<Item = &'a str>) -> String {
    let mut start = names.next().unwrap_or_default().to_owned();
    for name in names {
        let same = start.chars().zip(name.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        start.truncate(same);
    }
    start
}

/// The path that a text is for, with `~` for the `home` there.
fn typed_path(text: &str, home: &WorkerPath) -> Option<WorkerPath> {
    let text = text.trim();
    let is_windows = home.is_of_windows();
    let separators: &[char] = if is_windows { &['/', '\\'] } else { &['/'] };
    if let Some(rest) = text.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(separators)) {
        return Some(rest.split(separators).filter(|name| !name.is_empty()).fold(home.clone(), |folder, name| folder.join(name)));
    }
    let new = |text: &str| if is_windows { WorkerPath::of_windows(text.into()) } else { WorkerPath::of_unix(text.into()) };
    let trimmed = text.trim_end_matches(separators);
    if is_windows {
        let drive = trimmed.as_bytes().get(1) == Some(&b':');
        return drive.then(|| new(&if trimmed.len() == 2 { format!("{trimmed}\\") } else { trimmed.replace('/', "\\") }));
    }
    text.starts_with('/').then(|| new(if trimmed.is_empty() { "/" } else { trimmed }))
}

/// A path as it shows, with `~` for the `home` there.
fn shown_path(path: &WorkerPath, home: &WorkerPath) -> String {
    let (path, home) = (path.to_string(), home.to_string());
    match path.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path,
    }
}

impl OpenFolderDialog {
    fn new(machines: Vec<Machine>, machine: Machine, start: Option<WorkerPath>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(TextField::new);
        cx.subscribe_in(&path, window, |this, _, _: &TextFieldEvent, window, cx| this.path_typed(window, cx)).detach();
        cx.observe_global_in::<servers::Servers>(window, |this, window, cx| {
            this.read_machine(window, cx);
            cx.notify();
        })
        .detach();
        let places = cx.new(|cx| JbList::new(0, ROW_HEIGHT, |_, _, _| jolt_ui::tree::paint_nothing(), cx));
        let mut this = Self {
            machines,
            machine: Machine::Local,
            description: None,
            repositories: Vec::new(),
            places,
            columns: Vec::new(),
            listed: HashMap::new(),
            chosen: None,
            path,
            filled_in: String::new(),
            new_folder: None,
            error: None,
            is_done: false,
            start,
        };
        this.set_machine(machine, window, cx);
        this
    }

    fn set_machine(&mut self, machine: Machine, window: &mut Window, cx: &mut Context<Self>) {
        self.machine = machine.clone();
        (self.description, self.chosen, self.new_folder, self.error) = (None, None, None, None);
        (self.repositories, self.columns, self.listed) = Default::default();
        self.fill_in(cx);
        // The dialog may not be there yet, over which `ssh` asks something.
        cx.defer(move |cx| workers::connect(&machine, cx));
        self.read_machine(window, cx);
        cx.notify();
    }

    /// Reads where the user's folders are, once there is a connection.
    fn read_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.description.is_some() || Standing::of(&self.machine, cx) != Standing::Connected {
            return;
        }
        let machine = self.machine.clone();
        let Some(MachineDescription { home, roots, .. }) = servers::description(&machine, cx).cloned() else { return };
        let Some(home) = home.or_else(|| roots.first().cloned()) else { return };
        self.description = Some(Places { home: home.clone(), roots });
        self.show_places(window, cx);
        match self.start.take() {
            // Its columns show as if it were typed.
            Some(start) => self.path.update(cx, |path, cx| path.set_text(&shown_path(&start, &home), cx)),
            None => self.start_at(home, window, cx),
        }
        // Looking for repositories takes longer.
        let repositories = workers::ask_on(&machine, FindRepositoryFolders {}, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(repositories) = repositories.await else { return };
            this.update_in(cx, |this, window, cx| {
                if this.machine == machine {
                    this.repositories = repositories;
                    this.show_places(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Where the columns can start: the name, its icon and the folder.
    fn starts(&self) -> Vec<(SharedString, &'static str, WorkerPath)> {
        let Some(Places { home, roots }) = &self.description else { return Vec::new() };
        let name = |folder: &WorkerPath| SharedString::from(shown_path(folder, home));
        let repositories = self.repositories.iter().map(|folder| (name(folder), nodes::FOLDER, folder.clone()));
        let roots = roots.iter().map(|root| {
            let name = if roots.len() == 1 { "All folders".into() } else { root.to_string().into() };
            (name, nodes::FOLDER, root.clone())
        });
        std::iter::once(("Home".into(), "expui/nodes/homeFolder.svg", home.clone())).chain(repositories).chain(roots).collect()
    }

    fn show_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let starts = self.starts();
        let selected = self.columns.first().and_then(|column| starts.iter().position(|(.., folder)| *folder == column.folder));
        let folders: Vec<_> = starts.iter().map(|(.., folder)| folder.clone()).collect();
        let renderer = move |row: &ListRow, _: &mut Window, _: &mut App| match starts.get(row.row) {
            Some((name, path, _)) => paint_row(path, name.clone(), None),
            None => jolt_ui::tree::paint_nothing(),
        };
        self.places = cx.new(|cx| {
            let mut list = JbList::new(folders.len(), ROW_HEIGHT, renderer, cx).without_border();
            list.select(selected, cx);
            list
        });
        cx.subscribe_in(&self.places, window, move |this, _, event: &ListSelectionChanged, window, cx| {
            if let Some(folder) = event.0.and_then(|row| folders.get(row)) {
                this.start_at(folder.clone(), window, cx);
            }
        })
        .detach();
        cx.notify();
    }

    /// Has the columns start at a folder.
    fn start_at(&mut self, folder: WorkerPath, window: &mut Window, cx: &mut Context<Self>) {
        if self.columns.first().is_some_and(|column| column.folder == folder) && self.columns.len() == 1 {
            return;
        }
        self.columns.clear();
        self.chosen = Some(folder.clone());
        self.add_column(folder, window, cx);
        self.fill_in(cx);
    }

    /// Shows what is in a folder, in a column after the others.
    fn add_column(&mut self, folder: WorkerPath, window: &mut Window, cx: &mut Context<Self>) {
        let list = cx.new(|cx| JbList::new(0, ROW_HEIGHT, |_, _, _| jolt_ui::tree::paint_nothing(), cx).without_border());
        self.columns.push(Column { folder: folder.clone(), shown: None, error: None, list });
        self.fill_column(self.columns.len() - 1, window, cx);
        self.read(folder, window, cx);
    }

    /// Lists a folder again. What was there before shows until then.
    fn read(&mut self, folder: WorkerPath, window: &mut Window, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        let asked = workers::ask_on(&machine, BrowseFolders { folders: vec![folder.clone()] }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(listed) = asked.await.and_then(|mut folders| folders.pop()) else { return };
            this.update_in(cx, |this, window, cx| {
                if this.machine != machine || this.listed.insert(folder.clone(), listed.clone()).as_ref() == Some(&listed) {
                    return;
                }
                let columns = this.columns.iter().enumerate().filter(|(_, column)| column.folder == folder).map(|(at, _)| at);
                for at in columns.collect::<Vec<_>>() {
                    this.fill_column(at, window, cx);
                }
                this.check_typed(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The folders in a listed one that show in a column: hidden ones only if they are on the way to the chosen one.
    fn shown_in(&self, folder: &WorkerPath) -> Option<Vec<FolderInside>> {
        let shows =
            |inside: &&FolderInside| !inside.is_hidden || self.chosen.as_ref().is_some_and(|chosen| chosen.starts_with(&inside.path));
        Some(self.listed.get(folder)?.folders.iter().filter(shows).cloned().collect())
    }

    fn fill_column(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.columns[at].folder.clone();
        let Some(folders) = self.shown_in(&folder).map(Rc::new) else { return };
        if self.columns[at].shown.as_ref() == Some(&folders) {
            return;
        }
        let selected = self.chosen.as_ref().and_then(|chosen| folders.iter().position(|inside| chosen.starts_with(&inside.path)));
        let (rows, names) = (folders.clone(), folders.clone());
        let renderer = move |row: &ListRow, _: &mut Window, _: &mut App| match rows.get(row.row) {
            Some(inside) => {
                let path = if inside.is_repository { BRANCH } else { nodes::FOLDER };
                paint_row(path, name_of(&inside.path), inside.has_folders.then_some(general::CHEVRON_RIGHT))
            }
            None => jolt_ui::tree::paint_nothing(),
        };
        let this = cx.weak_entity();
        let had_focus = self.columns[at].list.focus_handle(cx).is_focused(window);
        let list = cx.new(|cx| {
            let key = move |key: &gpui::Keystroke, _: bool, window: &mut Window, cx: &mut App| {
                let step = match key.key.as_str() {
                    _ if key.modifiers.modified() => return false,
                    "left" => -1,
                    "right" => 1,
                    _ => return false,
                };
                this.update(cx, |this, cx| this.go_beside(at, step, window, cx)).is_ok()
            };
            let mut list = JbList::new(folders.len(), ROW_HEIGHT, renderer, cx)
                .without_border()
                .with_scrolling_actions(false, cx)
                .with_speed_search(move |row| names.get(row).map(|inside| name_of(&inside.path).to_string()).unwrap_or_default())
                .on_key(key);
            list.select(selected, cx);
            list
        });
        if had_focus {
            window.focus(&list.focus_handle(cx), cx);
        }
        let error = self.listed.get(&folder).and_then(|listed| listed.error.clone()).map(Into::into);
        cx.subscribe_in(&list, window, move |this, _, event: &ListSelectionChanged, window, cx| this.selected(at, event.0, window, cx))
            .detach();
        cx.subscribe_in(&list, window, |this, _, _: &RowDoubleClicked, window, cx| this.open(window, cx)).detach();
        self.columns[at] = Column { folder, shown: Some(folders), error, list };
    }

    /// A row of a column was selected.
    fn selected(&mut self, at: usize, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inside) = self.columns.get(at).and_then(|column| column.shown.as_ref()?.get(row?)).cloned() else { return };
        if self.chosen.as_ref() == Some(&inside.path) {
            return;
        }
        self.choose(at, &inside, window, cx);
        self.fill_in(cx);
    }

    fn choose(&mut self, at: usize, inside: &FolderInside, window: &mut Window, cx: &mut Context<Self>) {
        self.columns.truncate(at + 1);
        self.chosen = Some(inside.path.clone());
        (self.new_folder, self.error) = (None, None);
        if inside.has_folders {
            self.add_column(inside.path.clone(), window, cx);
        }
        cx.notify();
    }

    /// Left and Right go between the columns.
    fn go_beside(&mut self, at: usize, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(beside) = at.checked_add_signed(step) else { return };
        if step < 0 {
            // The folder that the column was of is the chosen one again.
            self.columns.truncate(at + 1);
            self.chosen = Some(self.columns[at].folder.clone());
            self.columns[at].list.update(cx, |list, cx| list.select(None, cx));
            self.fill_in(cx);
        }
        let Some(column) = self.columns.get(beside) else { return };
        let list = column.list.clone();
        window.focus(&list.focus_handle(cx), cx);
        if step > 0 && list.read(cx).selected().is_none() {
            list.update(cx, |list, cx| list.select(Some(0), cx));
        }
        cx.notify();
    }

    /// Has the field say which folder is chosen.
    fn fill_in(&mut self, cx: &mut Context<Self>) {
        let home = self.description.as_ref().map(|of| &of.home);
        let text = self.chosen.as_ref().zip(home).map(|(chosen, home)| shown_path(chosen, home)).unwrap_or_default();
        self.filled_in = text.clone();
        self.path.update(cx, |path, cx| {
            if path.text() != text {
                path.set_text(&text, cx);
                path.move_to_end(cx);
            }
        });
        cx.notify();
    }

    /// The columns follow what is typed.
    fn path_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.path.read(cx).text() == self.filled_in {
            return;
        }
        self.new_folder = None;
        self.check_typed(window, cx);
        cx.notify();
    }

    fn typed(&self, cx: &App) -> Option<WorkerPath> {
        typed_path(self.path.read(cx).text(), &self.description.as_ref()?.home)
    }

    /// Goes to the typed folder if it is there, as far as the listed ones say, and has the next one on the way listed.
    fn check_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.path.read(cx).text() == self.filled_in {
            return;
        }
        let (Some(typed), Some(description)) = (self.typed(cx), &self.description) else { return self.chosen = None };
        let start = if typed.starts_with(&description.home) { Some(&description.home) } else { None };
        let Some(start) = start.or_else(|| description.roots.iter().find(|root| typed.starts_with(root))).cloned() else {
            return self.chosen = None;
        };
        let mut way: Vec<_> = std::iter::successors(Some(typed.clone()), WorkerPath::parent).take_while(|path| *path != start).collect();
        way.reverse();
        (self.columns, self.chosen) = (Vec::new(), None);
        // Hidden ones on the way show.
        let chosen = Some(typed.clone());
        let mut inside = FolderInside { path: start.clone(), is_repository: false, has_folders: true, is_hidden: false };
        self.chosen = chosen.clone();
        self.add_listed(start, window, cx);
        for next in way {
            let Some(listed) = self.listed.get(&inside.path) else {
                self.chosen = None;
                return;
            };
            match listed.folders.iter().find(|folder| folder.path == next).cloned() {
                Some(folder) => inside = folder,
                None => return self.chosen = None,
            }
            if inside.has_folders {
                self.add_listed(inside.path.clone(), window, cx);
            }
        }
    }

    /// Adds a column, and lists its folder if that isn't.
    fn add_listed(&mut self, folder: WorkerPath, window: &mut Window, cx: &mut Context<Self>) {
        if !self.listed.contains_key(&folder) {
            return self.add_column(folder, window, cx);
        }
        let list = cx.new(|cx| JbList::new(0, ROW_HEIGHT, |_, _, _| jolt_ui::tree::paint_nothing(), cx).without_border());
        self.columns.push(Column { folder, shown: None, error: None, list });
        self.fill_column(self.columns.len() - 1, window, cx);
    }

    /// Completes the last name in the field. Whether there was something to complete.
    fn complete(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.path.read(cx).text().to_owned();
        let Some(home) = self.description.as_ref().map(|of| of.home.clone()) else { return false };
        let separator = if home.is_of_windows() { '\\' } else { '/' };
        let at = text.rfind(['/', separator]).map_or(0, |at| at + 1);
        let (before, start) = text.split_at(at);
        let folder = if start == "~" { None } else { typed_path(before, &home) };
        let Some(listed) = folder.and_then(|folder| self.listed.get(&folder)) else { return false };
        let names = listed.folders.iter().filter(|inside| !inside.is_hidden || start.starts_with('.'));
        let names: Vec<_> = names.map(|inside| name_of(&inside.path)).filter(|name| name.starts_with(start)).collect();
        let common = common_start(names.iter().map(|name| name.as_ref()));
        let end = if names.len() == 1 { separator.to_string() } else { String::new() };
        let completed = format!("{before}{common}{end}");
        if names.is_empty() || completed == text {
            return false;
        }
        self.path.update(cx, |path, cx| {
            path.set_text(&completed, cx);
            path.move_to_end(cx);
        });
        true
    }

    fn chosen_inside(&self) -> Option<&FolderInside> {
        let chosen = self.chosen.as_ref()?;
        self.listed.get(&chosen.parent()?)?.folders.iter().find(|inside| inside.path == *chosen)
    }

    fn is_connected(&self, cx: &App) -> bool {
        self.description.is_some() && Standing::of(&self.machine, cx) == Standing::Connected
    }

    fn goes_on(&self, cx: &App) -> bool {
        let has_name = self.new_folder.as_ref().is_none_or(|name| new_name(name.read(cx).text()).is_some());
        self.is_connected(cx) && self.chosen.is_some() && has_name
    }

    fn takes_folder(&self) -> bool {
        self.chosen.is_some() && self.new_folder.is_none()
    }

    /// Asks for the name of a folder in the chosen one.
    fn name_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.chosen.clone() else { return };
        if self.columns.last().is_none_or(|column| column.folder != folder) {
            self.add_column(folder, window, cx);
        }
        let name = cx.new(TextField::new);
        cx.subscribe(&name, |this, _, _: &TextFieldEvent, cx| {
            this.error = None;
            cx.notify();
        })
        .detach();
        window.focus(&name.focus_handle(cx), cx);
        self.new_folder = Some(name);
    }

    fn make_folder(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.chosen.clone() else { return };
        let (made, machine) = (folder.join(name), self.machine.clone());
        let root = machine.path(&folder);
        let answer = workers::change(&root, |_| MakeFolder { folder: made.clone() }, &Progress::default(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let made = answer.await.and_then(|answer| answer).map(|()| made);
            this.update_in(cx, |this, window, cx| {
                match made {
                    Ok(made) => {
                        this.new_folder = None;
                        this.listed.remove(&folder);
                        if let Some(home) = this.description.as_ref().map(|of| of.home.clone()) {
                            // The columns follow, once the folder is listed again.
                            this.path.update(cx, |path, cx| path.set_text(&shown_path(&made, &home), cx));
                            window.focus(&this.path.focus_handle(cx), cx);
                        }
                    }
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Does what the button at the end says.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.new_folder.as_ref().map(|name| name.read(cx).text().to_owned()) {
            if let Some(name) = new_name(&name) {
                self.make_folder(name, window, cx);
            }
            return;
        }
        self.is_done = self.chosen.is_some();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.goes_on(cx) && self.new_folder.is_none() {
            cx.defer_in(window, |_, window, cx| DialogWrapper::close_window(DialogResult::Button(OPEN), window, cx));
        }
    }

    fn render_column(&self, column: &Column, is_last: bool, width: f32, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = window_theme::info_foreground(theme);
        let new_folder = self.new_folder.as_ref().filter(|_| is_last).map(|name| {
            let field = BorderedField::new(name.clone(), width).outline(self.error.is_some().then_some(Outline::Error));
            div().flex_none().w(px(width)).child(field)
        });
        let text = match (&column.error, &column.shown) {
            (Some(error), _) => Some((error.clone(), error_foreground(theme))),
            (None, Some(shown)) if shown.is_empty() => Some(("No folders".into(), muted)),
            _ => None,
        };
        let content = match text {
            Some((text, color)) => div().p(px(GAP)).text_color(color).child(text),
            None => div().size_full().child(column.list.clone()),
        };
        let border = theme.color_or("Component.borderColor", 0x4E5157);
        let frame = div().flex_none().w(px(width)).h_full().flex().flex_col().border_r_1().border_color(border);
        frame.children(new_folder).child(content.flex_1().min_h_0()).into_any_element()
    }

    fn render_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = window_theme::info_foreground(theme);
        if self.description.is_none() {
            let text = connection_text(&self.machine, cx).unwrap_or_else(|| "Connecting\u{2026}".into());
            let tries = matches!(Standing::of(&self.machine, cx), Standing::Lost { .. } | Standing::Refused { .. });
            let machine = self.machine.clone();
            let link = tries.then(|| LinkLabel::new("try-now", "Try Now").on_click(move |_, _, cx| workers::connect(&machine, cx)));
            let middle = div().size_full().flex().flex_col().items_center().justify_center().gap(px(GAP)).px(px(4. * GAP));
            return middle.child(div().text_color(muted).child(text)).children(link).into_any_element();
        }
        let border = theme.color_or("Component.borderColor", 0x4E5157);
        let places = div().flex_none().w(px(PLACES)).h_full().border_r_1().border_color(border).child(self.places.clone());
        let width = ((INNER - 2. - PLACES) / COLUMNS as f32).floor();
        let first = self.columns.len().saturating_sub(COLUMNS);
        let last = self.columns.len().saturating_sub(1);
        let columns: Vec<_> =
            self.columns.iter().enumerate().skip(first).map(|(at, column)| self.render_column(column, at == last, width, cx)).collect();
        div().size_full().flex().child(places).children(columns).into_any_element()
    }
}

/// The name of a new folder, if that is one.
fn new_name(text: &str) -> Option<&str> {
    let name = text.trim();
    (!name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])).then_some(name)
}

fn name_of(path: &WorkerPath) -> SharedString {
    path.file_name().map_or_else(|| path.to_string(), |name| name.into_owned()).into()
}

/// A row with an icon, a name and what is at its end.
fn paint_row(path: &'static str, name: SharedString, end: Option<&'static str>) -> jolt_ui::tree::CellPainter {
    Rc::new(move |_, _| {
        let row = div().size_full().flex().items_center().gap(px(GAP)).line_height(px(ROW_HEIGHT)).px(px(GAP));
        let row = row.child(div().flex_none().child(icon(path).size(px(16.))));
        let row = row.child(div().flex_1().min_w_0().truncate().child(name.clone()));
        row.children(end.map(|path| div().flex_none().child(icon(path).size(px(16.))))).into_any_element()
    })
}

impl Render for OpenFolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_there = self.chosen.is_some() || self.description.is_none();
        let is_repository = self.chosen_inside().is_some_and(|inside| inside.is_repository);
        let head = (self.machines.len() > 1).then(|| {
            let segments = self.machines.iter().map(|machine| Segment::text(machine_name(machine))).collect();
            let selected = self.machines.iter().position(|machine| *machine == self.machine);
            let this = cx.weak_entity();
            let machines = SegmentedButton::new("machines", segments, selected).on_select(move |at, window, cx| {
                this.update(cx, |this, cx| {
                    if let Some(machine) = this.machines.get(at).cloned() {
                        this.set_machine(machine, window, cx);
                    }
                })
                .ok();
            });
            div().flex_none().h(px(HEAD)).child(machines)
        });
        let area = self.render_area(cx);
        let theme = cx.theme();
        let (muted, border) = (window_theme::info_foreground(theme), theme.color_or("Component.borderColor", 0x4E5157));
        let note: SharedString = match &self.error {
            Some(error) => error.clone(),
            None if is_repository => "Repository".into(),
            None => "".into(),
        };
        let note_color = if self.error.is_some() { error_foreground(theme) } else { muted };
        const NOTE_WIDTH: f32 = 160.;
        let width = INNER - LABEL_WIDTH - NOTE_WIDTH + FOCUS;
        let field = BorderedField::new(self.path.clone(), width).outline((!is_there).then_some(Outline::Error));
        let field = div()
            .flex_none()
            .h(px(FIELD_ROW))
            .flex()
            .items_end()
            .child(div().w(px(LABEL_WIDTH - FOCUS)).h(px(28.)).line_height(px(28.)).child("Path:"))
            .child(div().flex_none().w(px(width)).child(field))
            .child(div().w(px(NOTE_WIDTH)).h(px(28.)).line_height(px(28.)).px(px(GAP)).truncate().text_color(note_color).child(note));
        let area = div().flex_none().h(px(AREA)).border_1().border_color(border).rounded(px(4.)).overflow_hidden().child(area);
        div()
            .size_full()
            .flex()
            .flex_col()
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(window_theme::foreground(theme))
            .on_action(cx.listener(|this, _: &dialog::FocusNextComponent, window, cx| {
                if !this.path.focus_handle(cx).is_focused(window) || !this.complete(cx) {
                    cx.propagate();
                }
            }))
            .children(head)
            .child(area)
            .child(field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_on_the_server() {
        let home = WorkerPath::of_unix("/home/dana".into());
        let unix = |text: &str| Some(WorkerPath::of_unix(text.into()));
        assert_eq!(typed_path("~", &home), unix("/home/dana"));
        assert_eq!(typed_path("~/work/lamp/", &home), unix("/home/dana/work/lamp"));
        assert_eq!(typed_path("/", &home), unix("/"));
        assert_eq!(typed_path(" /srv/www/ ", &home), unix("/srv/www"));
        assert_eq!((typed_path("work", &home), typed_path("~work", &home)), (None, None));
        assert_eq!(shown_path(&unix("/home/dana/work").unwrap(), &home), "~/work");
        assert_eq!(shown_path(&unix("/home/danae").unwrap(), &home), "/home/danae");
        let home = WorkerPath::of_windows("C:\\Users\\dana".into());
        let windows = |text: &str| Some(WorkerPath::of_windows(text.into()));
        assert_eq!(typed_path("~/work", &home), windows("C:\\Users\\dana\\work"));
        assert_eq!((typed_path("d:", &home), typed_path("D:/lamp", &home)), (windows("d:\\"), windows("D:\\lamp")));
    }

    #[test]
    fn what_names_have_in_common() {
        assert_eq!(common_start(["lamp", "lantern"].into_iter()), "la");
        assert_eq!(common_start(["lamp"].into_iter()), "lamp");
        assert_eq!(common_start(["für", "fürst", "fü"].into_iter()), "fü");
        assert_eq!((new_name(" a b "), new_name("a/b"), new_name("..")), (Some("a b"), None, None));
    }
}
